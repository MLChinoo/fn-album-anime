//! 用模拟的飞牛服务和假的识别程序，走完整流程。

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fs;
use std::path::Path;
use std::sync::atomic::Ordering::Relaxed;
use std::sync::{Arc, Mutex};

use axum::extract::{Path as UrlPath, Query, State};
use axum::http::{StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use bundle::{LAUNCHER_API, MANIFEST, Manifest, RUNTIME, SERVER, SIGNATURE, Version, hex, sha256_file};
use ed25519_dalek::{Signer, SigningKey};
use fnos::{Endpoint, Session};
use futures_util::future::BoxFuture;
use recognize::{Analysis, BBox, FEATURE_LEN, Person};
use serde_json::{Value, json};
use tempfile::TempDir;

use crate::app::App;
use crate::engine::{self, Next, Scanner};
use crate::settings::Settings;
use crate::update::Updater;
use crate::worker::{Analyzer, Reply, WorkerError};
use crate::{api, db, writer};

// ---- 模拟飞牛 ----

#[derive(Default)]
struct FakeNas {
    albums: BTreeMap<i64, BTreeSet<i64>>,
    /// 照片 id → 图片内容（交给假识别程序解读）
    photos: BTreeMap<i64, String>,
    kinds: HashMap<i64, &'static str>,
    /// 照片日期，默认 2026:01:01
    days: HashMap<i64, &'static str>,
    writes: Vec<(i64, Vec<i64>)>,
    /// 回收站里的照片
    bin: BTreeMap<i64, String>,
    /// 报告成功但实际没写
    lie: bool,
    reject_writes: bool,
    unauthorized: bool,
    image_down: bool,
}

type Fake = Arc<Mutex<FakeNas>>;
type Q = Query<HashMap<String, String>>;

fn photo(n: &FakeNas, id: i64) -> Value {
    json!({"id": id, "photoUUID": format!("u{id}"), "category": "photo", "fileType": n.kinds.get(&id).unwrap_or(&"jpeg"),
        "fileName": format!("{id}.jpg"), "dateTime": format!("{} 00:{:02}:{:02}", n.days.get(&id).unwrap_or(&"2026:01:01"), id / 60, id % 60),
        "additional": {"thumbnail": {"mUrl": format!("/img/{id}"), "sUrl": format!("/img/{id}")}}})
}

fn page(ids: Vec<i64>, n: &FakeNas, q: &Q) -> Response {
    let (o, l): (usize, usize) = (q["offset"].parse().unwrap(), q["limit"].parse().unwrap());
    good(json!({"list": ids.into_iter().skip(o).take(l).map(|i| photo(n, i)).collect::<Vec<_>>()}))
}

fn good(data: Value) -> Response {
    Json(json!({"code": 0, "data": data})).into_response()
}

async fn fake_nas() -> (Fake, Endpoint) {
    let fake = Fake::default();
    let app = Router::new()
        .route("/p/api/v1/album/list", get(async |State(n): State<Fake>| {
            let n = n.lock().unwrap();
            good(json!({"list": n.albums.iter().map(|(id, p)| json!({"albumId": id, "albumName": format!("角色{id}"), "photoCount": p.len()})).collect::<Vec<_>>()}))
        }))
        .route("/p/api/v1/album/photos", get(async |State(n): State<Fake>, q: Q| {
            let n = n.lock().unwrap();
            page(n.albums[&q["album_id"].parse().unwrap()].iter().copied().collect(), &n, &q)
        }))
        .route("/p/api/v1/gallery/timeline", get(async |State(n): State<Fake>| good(json!({"list": [{"year": 2026, "itemCount": n.lock().unwrap().photos.len()}]}))))
        .route("/p/api/v1/gallery/getList", get(async |State(n): State<Fake>, q: Q| {
            let n = n.lock().unwrap();
            page(n.photos.keys().copied().collect(), &n, &q)
        }))
        .route("/p/api/v1/gallery/addTo/album", post(async |State(n): State<Fake>, Json(b): Json<Value>| {
            let mut n = n.lock().unwrap();
            let (album, ids) = (b["album_id"].as_i64().unwrap(), b["ids"].as_array().unwrap().iter().map(|i| i.as_i64().unwrap()).collect::<Vec<_>>());
            assert_eq!(b["album_name"], format!("角色{album}"));
            n.writes.push((album, ids.clone()));
            if n.reject_writes {
                return Json(json!({"code": 500, "msg": "写入被拒绝"})).into_response();
            }
            if !n.lie {
                n.albums.get_mut(&album).unwrap().extend(ids);
            }
            good(Value::Null)
        }))
        .route("/p/api/v1/recycle-bin/{action}", post(async |State(n): State<Fake>, UrlPath(action): UrlPath<String>, Json(b): Json<Value>| {
            let mut n = n.lock().unwrap();
            if n.reject_writes {
                return Json(json!({"code": 500, "msg": "没有权限"})).into_response();
            }
            for id in b["ids"].as_array().unwrap().iter().map(|i| i.as_i64().unwrap()) {
                let FakeNas { photos, bin, .. } = &mut *n;
                let (from, to) = if action == "add" { (photos, bin) } else { assert_eq!(action, "restore"); (bin, photos) };
                let x = from.remove(&id).unwrap();
                to.insert(id, x);
            }
            good(Value::Null)
        }))
        .route("/img/{id}", get(async |State(n): State<Fake>, UrlPath(id): UrlPath<i64>| {
            let n = n.lock().unwrap();
            if n.image_down {
                return StatusCode::BAD_GATEWAY.into_response();
            }
            ([(header::CONTENT_TYPE, "image/jpeg")], n.photos[&id].clone()).into_response()
        }))
        .layer(axum::middleware::from_fn_with_state(fake.clone(), async |State(n): State<Fake>, r: axum::extract::Request, next: axum::middleware::Next| {
            if n.lock().unwrap().unauthorized { StatusCode::UNAUTHORIZED.into_response() } else { next.run(r).await }
        }))
        .with_state(fake.clone());
    let url = listen(app).await;
    (fake, Endpoint { url, cert_sha256: None })
}

async fn listen(app: Router) -> String {
    let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", l.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(l, app).await.unwrap() });
    url
}

// ---- 假的识别程序 ----

/// 图片内容如 `1:0.05 2:0.15`：画了角色 1 和 2，数字越大越不像本人。
/// 特殊内容：`real` 实拍，`bad` 坏图，`crash` 让识别程序崩溃。
#[derive(Clone, Default)]
struct FakeAnalyzer(Arc<Mutex<Vec<String>>>, Arc<Mutex<Option<(Arc<App>, Settings)>>>);

/// 与角色 n 的标准形象距离恰为 d 的单位向量
fn feature(n: usize, d: f32) -> Vec<f32> {
    let mut v = vec![0.0; FEATURE_LEN];
    let cos = 1.0 - 2.0 * d;
    (v[n], v[400 + n]) = (cos, (1.0 - cos * cos).max(0.0).sqrt());
    v
}

fn parse(text: &str) -> Vec<Person> {
    text.split(' ').map(|p| {
        let mut x = p.split(':');
        let (n, d) = (x.next().unwrap().parse().unwrap(), x.next().unwrap().parse().unwrap());
        let area = x.next().map_or(0.3, |a| a.parse().unwrap());
        Person { bbox: BBox { x0: 0, y0: 0, x1: 10, y1: 10 }, area, score: 0.9, feature: feature(n, d) }
    }).collect()
}

impl Analyzer for FakeAnalyzer {
    fn analyze<'a>(&'a mut self, image: &'a [u8], _: u32) -> BoxFuture<'a, Result<Reply, WorkerError>> {
        Box::pin(async move {
            let text = String::from_utf8(image.to_vec()).unwrap();
            self.0.lock().unwrap().push(text.clone());
            let change = self.1.lock().unwrap().take();
            if let Some((app, s)) = change {
                app.db.tx(move |c| s.save(c)).await.unwrap();
            }
            match text.as_str() {
                "bad" => Ok(Reply::BadImage("坏图".into())),
                "crash" => Err(WorkerError::Crashed(anyhow::anyhow!("崩溃"))),
                "real" => Ok(Reply::Done(Analysis { anime: 0.1, people: vec![] })),
                t => Ok(Reply::Done(Analysis { anime: 0.9, people: parse(t) })),
            }
        })
    }
    fn release(&mut self) {}
}

// ---- 测试环境 ----

struct World {
    dir: TempDir,
    app: Arc<App>,
    nas: Fake,
    scanner: Scanner,
    analyzed: FakeAnalyzer,
}

fn session(endpoint: Endpoint, token: &str) -> Session {
    Session { endpoint, token: token.into(), long_token: String::new(), secret: String::new(), device_id: String::new() }
}

fn updater(base: Option<String>) -> Updater {
    Updater::new(base, vec![key(1).verifying_key()], LAUNCHER_API, Version(1, 0, 0))
}

impl World {
    /// 角色 1、2 各 8 张单人参考图；角色 3 是只有 3 张的小相册；另有一个未启用的相册 9。
    async fn new(unsorted: &[(i64, &str)]) -> Self {
        let (nas, endpoint) = fake_nas().await;
        {
            let mut n = nas.lock().unwrap();
            for (album, count) in [(1, 8), (2, 8), (3, 3), (9, 1)] {
                let ids: BTreeSet<i64> = (0..count).map(|i| album * 100 + i).collect();
                n.photos.extend(ids.iter().map(|i| (*i, format!("{album}:0"))));
                n.albums.insert(album, ids);
            }
            n.photos.extend(unsorted.iter().map(|(i, t)| (*i, t.to_string())));
        }
        let dir = tempfile::tempdir().unwrap();
        let app = Self::open(dir.path(), None).await;
        app.nas.connect(session(endpoint, "T")).unwrap();
        let analyzed = FakeAnalyzer::default();
        let mut w = Self { scanner: Scanner::new(app.clone(), Box::new(analyzed.clone())), dir, app, nas, analyzed };
        assert_eq!(w.scanner.step().await.unwrap(), Next::Again); // 首次同步
        w.sql("UPDATE albums SET enabled=1 WHERE id<>9").await;
        w
    }

    async fn open(dir: &Path, base: Option<String>) -> Arc<App> {
        let mut app = App::open(dir.to_owned(), None, updater(base)).await.unwrap();
        app.undo_seconds = 0;
        Arc::new(app)
    }

    async fn scan(&mut self) {
        while self.scanner.step().await.unwrap() == Next::Again {}
    }

    async fn sync(&mut self) {
        self.app.sync_now.store(true, Relaxed);
        self.scan().await;
    }

    async fn sql(&self, sql: &'static str) {
        self.app.db.call(move |c| Ok(c.execute_batch(sql)?)).await.unwrap();
    }

    async fn text(&self, sql: &'static str) -> String {
        self.app.db.call(move |c| Ok(c.query_row(&format!("SELECT ifnull(group_concat(x, ' '), '') FROM ({sql})"), [], |r| r.get(0))?)).await.unwrap()
    }

    async fn tiers(&self) -> String {
        self.text("SELECT id||'='||tier AS x FROM photos WHERE tier IS NOT NULL ORDER BY id").await
    }

    async fn proposals(&self) -> String {
        self.text("SELECT photo_id||'>'||album_id AS x FROM proposals ORDER BY photo_id, album_id").await
    }

    async fn write_all(&self) {
        while engine::write_step(&self.app).await.unwrap().is_zero() {}
    }

    fn written(&self) -> Vec<(i64, Vec<i64>)> {
        self.nas.lock().unwrap().writes.clone()
    }

    async fn group(&self, album: i64, accept: &'static [i64], hold: &'static [i64]) -> i64 {
        self.app.db.tx(move |c| crate::review::decide_group(c, album, accept, hold)).await.unwrap().0
    }

    async fn photo(&self, photo: i64, albums: &'static [i64]) -> Option<i64> {
        self.app.db.tx(move |c| crate::review::decide_photo(c, photo, albums)).await.unwrap()
    }
}

macro_rules! test {
    ($($(#[$attr:meta])* async fn $name:ident() $body:block)*) => {$(
        $(#[$attr])*
        #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
        async fn $name() $body
    )*};
}

test! {

async fn scan_sorts_photos_into_tiers() {
    let mut w = World::new(&[
        (1, "1:0.05"), (2, "2:0.15"), (3, "1:0.4"), (4, "real"), (5, "3:0.02"),
        (6, "1:0.05 2:0.06"), (7, "1:0.05 2:0.06:0.01"), (8, "9:0"), (9, "1:0.01"),
    ]).await;
    w.nas.lock().unwrap().kinds.insert(9, "HEIC");
    w.sync().await;
    // 5：小相册不进整组确认；7：太小的人物不参与；8：相册没启用；9：相机格式跳过
    assert_eq!(w.tiers().await, "1=high 2=maybe 3=unknown 5=maybe 6=high 7=high 8=unknown");
    assert_eq!(w.proposals().await, "1>1 2>2 5>3 6>1 6>2 7>1");
    assert_eq!(w.analyzed.0.lock().unwrap().iter().filter(|t| *t == "9:0").count(), 1, "不启用的相册不应识别");
    assert!(w.written().is_empty(), "未经确认不能写入");
    w.write_all().await;
    assert!(w.written().is_empty(), "未经确认不能写入");
}

async fn rescan_only_handles_new_and_moved_photos() {
    let mut w = World::new(&[(1, "1:0.05"), (2, "1:0.06"), (3, "1:0.07")]).await;
    w.scan().await;
    let before = w.analyzed.0.lock().unwrap().len();
    {
        let mut n = w.nas.lock().unwrap();
        n.albums.get_mut(&9).unwrap().insert(1); // 用户自己归类了
        n.photos.remove(&2);                     // 用户删除了
        n.photos.insert(4, "2:0.05".into());
    }
    w.sync().await;
    assert_eq!(w.tiers().await, "3=high 4=high");
    assert_eq!(w.analyzed.0.lock().unwrap().len(), before + 1, "已识别过的不应重复识别");
}

async fn confirm_group_writes_once_and_verifies() {
    let mut w = World::new(&[(1, "1:0.05"), (2, "1:0.06"), (3, "1:0.07"), (6, "1:0.05 2:0.06")]).await;
    w.scan().await;
    w.group(1, &[1, 2, 6, 6, 999], &[3]).await; // 重复和不存在的照片应被忽略
    assert_eq!(w.tiers().await, "3=maybe 6=high");
    w.write_all().await;
    assert_eq!(w.written(), [(1, vec![1, 2, 6])]);
    assert_eq!(w.proposals().await, "3>1 6>2", "多人图的另一个角色仍等待确认");
    w.group(2, &[6], &[]).await;
    w.group(2, &[6], &[]).await; // 重复提交
    w.write_all().await;
    // 同步后，由本程序写入的照片不会再冒出来
    w.sync().await;
    assert_eq!(w.written(), [(1, vec![1, 2, 6]), (2, vec![6])]);
    assert_eq!((w.tiers().await, w.proposals().await), ("3=maybe".into(), "3>1".into()));
}

async fn held_photos_wait_for_individual_review() {
    // 4 画了两个角色；5 本来就是待确认，日期最新
    let mut w = World::new(&[(1, "1:0.05"), (2, "1:0.05"), (3, "1:0.05"), (4, "1:0.05 2:0.06"), (5, "2:0.15")]).await;
    w.scan().await;
    let list = async |w: &World| {
        let l = w.app.db.call(|c| crate::review::list(c, "maybe", 0, 60)).await.unwrap();
        l.iter().map(|p| format!("{}<{}", p["id"], p["moved_from"].as_str().unwrap_or("-"))).collect::<Vec<_>>().join(" ")
    };
    let batch = w.group(1, &[1], &[2, 4, 999]).await;
    assert_eq!(w.tiers().await, "2=maybe 3=high 4=maybe 5=maybe");
    assert_eq!(list(&w).await, "4<角色1 2<角色1 5<-", "移来的排在最前");
    assert_eq!(w.proposals().await, "2>1 3>1 4>1 4>2 5>2", "原来的角色仍是候选");
    // 已移走的，不能再被旧页面整组确认；多人图也不会留在另一个角色的分组里
    w.group(1, &[2, 4], &[]).await;
    w.group(2, &[4], &[]).await;
    assert!(w.app.db.call(|c| crate::review::group(c, 2, 0, 60)).await.unwrap().is_empty());
    // 重新同步、重新推导后仍留在待确认
    w.sync().await;
    w.app.db.tx(|c| crate::suggest::derive_all(c, &Settings::load(c)?)).await.unwrap();
    assert_eq!(w.tiers().await, "2=maybe 3=high 4=maybe 5=maybe");

    // 一起撤销：加入的和移走的都恢复
    assert_eq!(w.app.db.tx(move |c| crate::review::undo(c, batch)).await.unwrap(), (4 - 1, 0));
    assert_eq!(w.tiers().await, "1=high 2=high 3=high 4=high 5=maybe");

    // 看过之后：可以选回原来的角色，也可以换成别的，此时才记下“不是原来那个”
    w.group(1, &[], &[2, 4]).await;
    let back = w.photo(2, &[1]).await.unwrap();
    w.photo(4, &[2]).await.unwrap();
    assert_eq!(w.text("SELECT photo_id||':'||album_id||'='||accepted AS x FROM decisions ORDER BY 1").await, "2:1=1 4:1=0 4:2=1");
    // 撤销逐张确认后，回到待确认而不是高把握
    w.app.db.tx(move |c| crate::review::undo(c, back)).await.unwrap();
    assert_eq!(w.tiers().await, "1=high 2=maybe 3=high 5=maybe");
    w.photo(2, &[9]).await.unwrap();
    w.write_all().await;
    assert_eq!(w.written(), [(2, vec![4]), (9, vec![2])]);
    w.sync().await;
    assert_eq!(w.tiers().await, "1=high 3=high 5=maybe");
}

async fn ignored_photos_can_be_listed_and_put_back() {
    let mut w = World::new(&[(1, "1:0.05"), (2, "1:0.4"), (3, "2:0.4"), (4, "1:0.4")]).await;
    w.scan().await;
    for ids in [&[2][..], &[1, 3]] {
        w.app.db.tx(move |c| crate::review::mark(c, ids, "ignored")).await.unwrap();
    }
    w.app.db.tx(|c| crate::review::mark(c, &[4], "unknown")).await.unwrap();
    let list = async |w: &World| {
        let (l, n) = w.app.db.call(|c| Ok((crate::review::list(c, "ignored", 0, 60)?, crate::review::summary(c)?["ignored"].clone()))).await.unwrap();
        assert_eq!(n, l.len());
        l.iter().map(|p| p["id"].to_string()).collect::<Vec<_>>().join(" ")
    };
    assert_eq!(list(&w).await, "3 1 2", "最近忽略的在前，不含其他角色");
    // 用户在飞牛里自己归类后，不再列出
    w.nas.lock().unwrap().albums.get_mut(&9).unwrap().insert(3);
    w.sync().await;
    assert_eq!(list(&w).await, "1 2");
    assert_eq!(w.app.db.tx(|c| crate::review::unignore(c, &[1, 2, 4, 999])).await.unwrap(), 2);
    assert_eq!(w.tiers().await, "1=high 2=unknown", "回到原来的分档，标为其他角色的不受影响");
    assert_eq!(list(&w).await, "");
}

async fn recycling_needs_a_listed_photo_and_can_be_undone() {
    let mut w = World::new(&[(1, "1:0.05"), (2, "1:0.15"), (3, "2:0.4"), (4, "1:0.05 2:0.06")]).await;
    w.scan().await;
    w.app.db.tx(|c| crate::review::mark(c, &[3], "ignored")).await.unwrap();
    let url = listen(api::router(w.app.clone())).await;
    let http = client();
    assert_eq!(http.post(format!("{url}/api/review/photos/2/recycle")).send().await.unwrap().status().as_u16(), 401, "未登录不能删除");
    let r = http.post(format!("{url}/api/setup")).header("content-type", "application/json").body(r#"{"password":"long enough"}"#).send().await.unwrap();
    let cookie = r.headers()["set-cookie"].to_str().unwrap().split(';').next().unwrap().to_owned();
    let post = async |path: &str| http.post(format!("{url}/api{path}")).header("cookie", &cookie).send().await.unwrap().status().as_u16();
    let bin = |w: &World| w.nas.lock().unwrap().bin.keys().copied().collect::<Vec<_>>();

    // 已在相册里的参考图、不存在的照片，都不能删
    assert_eq!((post("/review/photos/100/recycle").await, post("/review/photos/999/recycle").await), (409, 409));
    // 等待加入相册的也不能删
    w.group(1, &[4], &[]).await;
    assert_eq!(post("/review/photos/4/recycle").await, 409);
    assert!(bin(&w).is_empty());
    // 飞牛拒绝时，照片仍留在列表里
    w.nas.lock().unwrap().reject_writes = true;
    assert_eq!(post("/review/photos/2/recycle").await, 502);
    w.nas.lock().unwrap().reject_writes = false;
    assert_eq!(w.tiers().await, "1=high 2=maybe 4=high");

    assert_eq!((post("/review/photos/2/recycle").await, post("/review/photos/3/recycle").await), (200, 200));
    assert_eq!(bin(&w), [2, 3]);
    assert_eq!(post("/review/photos/2/recycle").await, 409, "重复提交");
    w.sync().await;
    assert_eq!(w.tiers().await, "1=high 4=high");

    // 还原后回到原处，不重新识别
    let analyzed = w.analyzed.0.lock().unwrap().len();
    assert_eq!((post("/review/photos/2/restore").await, post("/review/photos/3/restore").await), (200, 200));
    assert_eq!(post("/review/photos/1/restore").await, 409);
    assert!(bin(&w).is_empty());
    w.sync().await;
    assert_eq!(w.tiers().await, "1=high 2=maybe 4=high");
    assert_eq!(w.text("SELECT id AS x FROM photos WHERE verdict='ignored'").await, "3");
    assert_eq!(w.analyzed.0.lock().unwrap().len(), analyzed);
}

async fn old_databases_gain_the_new_table() {
    let mut w = World::new(&[(1, "1:0.05")]).await;
    w.scan().await;
    w.sql("DROP TABLE held").await; // 0.1.3 的数据库
    let app = World::open(w.dir.path(), None).await;
    app.db.tx(|c| crate::review::decide_group(c, 1, &[], &[1])).await.unwrap();
    assert_eq!(w.tiers().await, "1=maybe");
    // 照片从图库删除后，记录一并清掉
    w.sql("DELETE FROM photos WHERE id=1").await;
    assert_eq!(w.text("SELECT photo_id AS x FROM held").await, "");
}

async fn undo_before_writing_and_not_after() {
    let mut w = World::new(&[(1, "1:0.05"), (2, "2:0.15"), (3, "3:0.4")]).await;
    w.scan().await;
    let start = w.tiers().await;
    let a = w.group(1, &[1], &[]).await;
    let b = w.photo(2, &[1, 3]).await.unwrap();
    let c = w.app.db.tx(|c| crate::review::mark(c, &[3], "ignored")).await.unwrap();
    assert_eq!(w.tiers().await, "");
    for batch in [a, b, c] {
        assert_eq!(w.app.db.tx(move |c| crate::review::undo(c, batch)).await.unwrap(), (1, 0));
    }
    assert_eq!(w.tiers().await, start);
    w.write_all().await;
    assert!(w.written().is_empty());

    let a = w.group(1, &[1], &[]).await;
    w.write_all().await;
    assert_eq!(w.app.db.tx(move |c| crate::review::undo(c, a)).await.unwrap(), (0, 1));
}

async fn undo_window_delays_writing() {
    let mut w = World::new(&[(1, "1:0.05")]).await;
    w.scan().await;
    w.group(1, &[1], &[]).await;
    let nas = w.app.nas.photos().unwrap();
    assert!(matches!(writer::step(&w.app.db, &nas, 30).await.unwrap(), writer::Step::Idle));
    assert!(matches!(writer::step(&w.app.db, &nas, 0).await.unwrap(), writer::Step::Wrote { count: 1, .. }));
}

async fn writing_stops_after_repeated_failures_and_resumes() {
    let mut w = World::new(&[(1, "1:0.05")]).await;
    w.scan().await;
    for lie in [true, false] {
        {
            let mut n = w.nas.lock().unwrap();
            (n.lie, n.reject_writes) = (lie, !lie);
            n.writes.clear();
        }
        w.group(1, &[1], &[]).await;
        for _ in 0..6 {
            engine::write_step(&w.app).await.unwrap();
        }
        assert_eq!(w.written().len(), 3, "连续失败 3 次后应停止");
        assert!(w.app.db.call(|c| writer::stopped(c)).await.unwrap().is_some());
        assert_eq!(w.text("SELECT state AS x FROM writes").await, "failed");
        w.app.db.tx(|c| writer::resume(c)).await.unwrap();
    }
    {
        let mut n = w.nas.lock().unwrap();
        (n.lie, n.reject_writes) = (false, false);
    }
    w.write_all().await;
    assert!(w.nas.lock().unwrap().albums[&1].contains(&1));
}

async fn crash_while_writing_does_not_write_twice() {
    let mut w = World::new(&[(1, "1:0.05"), (2, "1:0.06")]).await;
    w.scan().await;
    w.group(1, &[1, 2], &[]).await;
    // 照片 1 已写进飞牛，但程序在记录结果之前崩溃
    w.sql("UPDATE writes SET state='writing'").await;
    w.nas.lock().unwrap().albums.get_mut(&1).unwrap().insert(1);
    w.app = World::open(w.dir.path(), None).await;
    w.write_all().await;
    assert_eq!(w.written(), [(1, vec![2])]);
    assert_eq!(w.text("SELECT state AS x FROM writes").await, "done done");
}

async fn expired_session_keeps_everything() {
    let mut w = World::new(&[(1, "1:0.05"), (2, "1:0.06")]).await;
    w.scan().await;
    w.group(1, &[1], &[]).await;
    w.nas.lock().unwrap().unauthorized = true;
    engine::write_step(&w.app).await.unwrap();
    assert_eq!((w.app.nas.status().state, w.text("SELECT state||attempts AS x FROM writes").await), ("expired", "queued0".into()));
    w.nas.lock().unwrap().unauthorized = false;
    let endpoint = Endpoint { url: w.app.nas.status().url.unwrap(), cert_sha256: None };
    w.app.nas.connect(session(endpoint, "T2")).unwrap();
    w.write_all().await;
    assert_eq!(w.written(), [(1, vec![1])]);
    use std::os::unix::fs::PermissionsExt;
    assert_eq!(fs::metadata(w.dir.path().join("session.json")).unwrap().permissions().mode() & 0o777, 0o600);
}

async fn bad_images_are_skipped_but_outages_are_not_blamed() {
    let mut w = World::new(&[(1, "bad"), (2, "crash"), (3, "1:0.05")]).await;
    w.nas.lock().unwrap().image_down = true;
    for _ in 0..5 {
        assert!(w.scanner.step().await.is_err());
    }
    assert_eq!(w.text("SELECT id AS x FROM photos WHERE attempts>0 OR scan<>'pending'").await, "");
    w.nas.lock().unwrap().image_down = false;
    w.scan().await;
    assert_eq!(w.text("SELECT id||':'||attempts AS x FROM photos WHERE scan='failed' ORDER BY id").await, "1:3 2:3");
    assert_eq!(w.tiers().await, "3=high");
}

async fn resumes_after_restart_without_repeating() {
    let mut w = World::new(&[(1, "1:0.05"), (2, "2:0.05"), (3, "1:0.06"), (4, "2:0.06")]).await;
    for _ in 0..21 { // 19 张参考图 + 2 张待识别
        w.scanner.step().await.unwrap();
    }
    w.app = World::open(w.dir.path(), None).await;
    w.scanner = Scanner::new(w.app.clone(), Box::new(w.analyzed.clone()));
    w.scan().await;
    assert_eq!(w.tiers().await, "1=high 2=high 3=high 4=high");
    assert_eq!(w.analyzed.0.lock().unwrap().len(), 23);
}

async fn pause_window_and_settings() {
    let mut w = World::new(&[(1, "1:0.05"), (2, "1:0.15")]).await;
    let set = async |app: &App, s: Settings| app.db.tx(move |c| s.save(c)).await.unwrap();
    set(&w.app, Settings { paused: true, ..Default::default() }).await;
    assert_eq!(w.scanner.step().await.unwrap(), Next::Idle);
    let clock = w.text("SELECT strftime('%H','now','localtime') AS x").await.parse::<u32>().unwrap();
    let window = Some((format!("{:02}:00", (clock + 2) % 24), format!("{:02}:00", (clock + 3) % 24)));
    set(&w.app, Settings { window, ..Default::default() }).await;
    assert_eq!(w.scanner.step().await.unwrap(), Next::Idle);
    assert_eq!(w.app.status.lock().unwrap().phase, "waiting");
    w.app.force.store(true, Relaxed); // 手动开始时不受时段限制
    w.scan().await;
    assert_eq!(w.tiers().await, "1=high 2=maybe");
    assert!(!w.app.force.load(Relaxed));
}

async fn date_range_limits_unsorted_photos_only() {
    let mut w = World::new(&[(1, "1:0.05"), (2, "1:0.05"), (3, "1:0.05"), (4, "1:0.05 2:0.06"), (5, "2:0.05")]).await;
    {
        let mut n = w.nas.lock().unwrap();
        n.days.extend([(1, "2024:12:31"), (2, "2025:01:01"), (3, "2025:12:31"), (4, "2024:06:01"), (5, "2026:01:01")]);
        n.days.extend((100..108).map(|i| (i, "2019:01:01"))); // 角色 1 的参考图都很旧
    }
    let set = async |w: &World, since: Option<&str>, until: Option<&str>| {
        let s = Settings { since: since.map(Into::into), until: until.map(Into::into), ..Default::default() };
        w.app.db.tx(move |c| { s.save(c)?; crate::suggest::derive_all(c, &s) }).await.unwrap();
    };
    let count = async |w: &World| w.app.db.call(|c| crate::suggest::count_unsorted(c, &Settings::load(c)?)).await.unwrap();
    set(&w, Some("2025-01-01"), Some("2025-12-31")).await;
    w.sync().await;
    assert_eq!(w.tiers().await, "2=high 3=high", "含首尾两天，参考图不受限制");
    assert_eq!(count(&w).await, (2, 0));

    // 放宽后只识别新增的部分
    let before = w.analyzed.0.lock().unwrap().len();
    set(&w, None, Some("2025-12-31")).await;
    assert_eq!(count(&w).await, (4, 2));
    w.scan().await;
    assert_eq!(w.tiers().await, "1=high 2=high 3=high 4=high");
    assert_eq!(w.analyzed.0.lock().unwrap().len(), before + 2);

    // 收窄后隐藏未审核的，已确认的照常写入；隐藏的照片不能被旧页面确认
    w.group(1, &[1, 4], &[]).await;
    set(&w, Some("2025-06-01"), None).await;
    assert_eq!(w.tiers().await, "3=high");
    w.group(1, &[2], &[]).await;
    assert_eq!(w.photo(2, &[1]).await, None);
    w.write_all().await;
    assert_eq!(w.written(), [(1, vec![1, 4])]);
    w.sync().await;
    assert_eq!(w.tiers().await, "3=high 5=high");

    // 再放宽，之前的结果直接恢复，不重新识别
    let before = w.analyzed.0.lock().unwrap().len();
    set(&w, None, None).await;
    w.scan().await;
    assert_eq!((w.tiers().await, w.proposals().await), ("2=high 3=high 4=high 5=high".into(), "2>1 3>1 4>2 5>2".into()));
    assert_eq!(w.analyzed.0.lock().unwrap().len(), before);
}

async fn settings_changed_while_analyzing_take_effect() {
    let mut w = World::new(&[(1, "1:0.05")]).await;
    w.scan().await;
    assert_eq!(w.tiers().await, "1=high");
    w.sql("UPDATE photos SET scan='pending', tier=NULL WHERE id=1").await;
    // 识别开始之后、归档之前，用户把这张排除在范围外
    *w.analyzed.1.lock().unwrap() = Some((w.app.clone(), Settings { since: Some("2027-01-01".into()), ..Default::default() }));
    w.scan().await;
    assert_eq!(w.tiers().await, "");
}

async fn confirmed_photos_become_references() {
    let mut w = World::new(&[(1, "3:0.05"), (2, "3:0.17")]).await;
    w.scan().await;
    let key = w.text("SELECT value AS x FROM meta WHERE key='refs_key'").await;
    w.photo(1, &[3]).await.unwrap();
    w.write_all().await;
    w.app.learned_at.store(db::now() - 601, Relaxed);
    w.scan().await;
    assert_ne!(w.text("SELECT value AS x FROM meta WHERE key='refs_key'").await, key);
}

async fn daily_backup_is_usable_and_limited() {
    let w = World::new(&[]).await;
    let dir = w.dir.path().join("backups");
    for d in 10..20 {
        fs::write(dir.join(format!("daily-2020-01-{d}.db")), "").unwrap();
    }
    for (i, v) in ["0.9.0", "0.10.0", "0.2.0"].iter().enumerate() {
        fs::create_dir(dir.join(format!("before-{v}"))).unwrap();
        let f = fs::File::create(dir.join(format!("before-{v}/app.db"))).unwrap();
        f.set_modified(std::time::SystemTime::UNIX_EPOCH + std::time::Duration::from_secs([10, 30, 20][i])).unwrap();
    }
    engine::daily(&w.app).await.unwrap();
    engine::daily(&w.app).await.unwrap();
    let (updates, mut all): (Vec<_>, Vec<_>) = fs::read_dir(&dir).unwrap().map(|e| e.unwrap().path()).partition(|p| p.is_dir());
    all.sort();
    assert_eq!(updates, [dir.join("before-0.10.0")], "更新备份只留最近一份");
    assert_eq!(all.len(), 7);
    let c = rusqlite::Connection::open(all.last().unwrap()).unwrap();
    assert_eq!(c.query_row("SELECT count(*) FROM albums", [], |r| r.get::<_, i64>(0)).unwrap(), 4);
}

/// 与真实图库同等规模。手动运行：cargo test --release -p server -- --ignored --nocapture
#[ignore]
async fn full_size_library() {
    let dir = tempfile::tempdir().unwrap();
    let app = World::open(dir.path(), None).await;
    app.db.tx(|c| {
        for a in 1..=113 {
            c.execute("INSERT INTO albums VALUES (?,?,97,1,0)", (a, format!("角色{a}")))?;
        }
        for id in 1..=25_000i64 {
            let scan = if id <= 21_000 { "done" } else { "pending" };
            c.execute("INSERT INTO photos (id,uuid,name,kind,taken,m_url,s_url,scan,anime,people) VALUES (?1,'u','n','jpeg',?3,'m','s',?2,0.9,1)", (id, scan, format!("{}:01:01 00:00:00", 2017 + id % 10)))?;
            if id <= 11_000 {
                c.execute("INSERT INTO members VALUES (?,?)", (id % 113 + 1, id))?;
            }
            if scan == "done" && (id <= 2_500 || id > 11_000) {
                let f = feature((id % 113 + 1) as usize, (id % 17) as f32 / 100.0);
                c.execute("INSERT INTO people (photo_id,bbox,area,score,feature) VALUES (?,'[]',0.3,0.9,?)", (id, db::feature_blob(&f)))?;
            }
        }
        Ok(())
    }).await.unwrap();
    let s = Settings { since: Some("2025-01-01".into()), ..Default::default() };
    app.db.tx(move |c| s.save(c)).await.unwrap();
    macro_rules! time {
        ($what:literal, $e:expr) => {{ let t = std::time::Instant::now(); let r = $e; println!("{}：{:?}", $what, t.elapsed()); r }};
    }
    let refs = time!("载入参考库", app.db.call(|c| crate::suggest::References::load(c, &Settings::load(c)?)).await.unwrap());
    time!("全部重排", crate::suggest::rank_all(&app.db, Arc::new(refs)).await.unwrap());
    time!("重新推导", app.db.tx(|c| crate::suggest::derive_all(c, &Settings::load(c)?)).await.unwrap());
    time!("取下一张参考图", app.db.call(|c| crate::suggest::reference_work(c, &Settings::load(c)?)).await.unwrap());
    time!("取下一张待识别", app.db.call(|c| crate::suggest::next_unsorted(c, &Settings::load(c)?)).await.unwrap()).unwrap();
    time!("统计未归类", app.db.call(|c| crate::suggest::count_unsorted(c, &Settings::load(c)?)).await.unwrap());
    let summary = time!("审核概况", app.db.call(|c| crate::review::summary(c)).await.unwrap());
    time!("逐张列表", app.db.call(|c| crate::review::list(c, "maybe", 0, 60)).await.unwrap());
    println!("高把握 {}，待确认 {}，未知 {}", summary["high"], summary["maybe"], summary["unknown"]);
    println!("{}", fs::read_to_string("/proc/self/status").unwrap().lines().filter(|l| l.starts_with("VmHWM")).collect::<String>());
}

// ---- 接口 ----

async fn api_requires_login_and_same_origin() {
    let w = World::new(&[(1, "1:0.05")]).await;
    let url = listen(api::router(w.app.clone())).await;
    let http = client();
    let call = async |method: &str, path: &str, cookie: &str, body: Value| {
        let mut r = http.request(method.parse().unwrap(), format!("{url}/api{path}")).header("cookie", cookie);
        if method != "GET" {
            r = r.header("content-type", "application/json").body(body.to_string());
        }
        let r = r.send().await.unwrap();
        let cookie = r.headers().get("set-cookie").map(|v| v.to_str().unwrap().split(';').next().unwrap().to_owned());
        (r.status().as_u16(), cookie, r.bytes().await.unwrap())
    };
    for path in ["/albums", "/review", "/photos/1/s", "/settings", "/update", "/tasks", "/events", "/writes"] {
        assert_eq!(call("GET", path, "", Value::Null).await.0, 401, "{path}");
    }
    assert_eq!(call("POST", "/review/group/1", "", json!({"accept": [1]})).await.0, 401);
    assert_eq!(call("POST", "/setup", "", json!({"password": "short"})).await.0, 400);
    let (code, cookie, _) = call("POST", "/setup", "", json!({"password": "long enough"})).await;
    let cookie = cookie.unwrap();
    assert_eq!(code, 200);
    assert_eq!(call("POST", "/setup", "", json!({"password": "another one"})).await.0, 409, "只能设置一次");

    for path in ["/albums", "/review", "/review/group/1", "/review/photos?tier=high", "/settings", "/update", "/tasks", "/events", "/writes", "/state"] {
        assert_eq!(call("GET", path, &cookie, Value::Null).await.0, 200, "{path}");
    }
    let (code, _, image) = call("GET", "/photos/1/m", &cookie, Value::Null).await;
    assert_eq!((code, &image[..]), (200, &b"1:0.05"[..]));
    assert_eq!(call("GET", "/photos/12345/m", &cookie, Value::Null).await.0, 404);
    assert_eq!(call("PUT", "/settings", &cookie, json!({"high": 0.5})).await.0, 400);
    assert_eq!(call("PUT", "/settings", &cookie, json!({"high": 0.1})).await.0, 200);
    assert_eq!(call("POST", "/settings/preview", "", json!({})).await.0, 401);
    for (since, want) in [("2026-01-01", 1), ("2026-01-02", 0)] {
        let (code, _, body) = call("POST", "/settings/preview", &cookie, json!({"since": since})).await;
        assert_eq!((code, serde_json::from_slice::<Value>(&body).unwrap()["pending"].clone()), (200, json!(want)));
    }
    assert_eq!(call("POST", "/settings/preview", &cookie, json!({"since": "' OR 1"})).await.0, 400);
    let saved: Value = serde_json::from_slice(&call("GET", "/settings", &cookie, Value::Null).await.2).unwrap();
    assert_eq!(saved["since"], Value::Null, "预览不应保存");

    // 别的网页冒用登录状态
    let r = http.post(format!("{url}/api/tasks/scan")).header("cookie", &cookie).header("origin", "http://127.0.0.1:1").send().await.unwrap();
    assert_eq!(r.status().as_u16(), 403);

    // 改密码后旧会话失效
    let (code, new, _) = call("POST", "/password", &cookie, json!({"password": "long enough", "new_password": "even longer"})).await;
    assert_eq!((code, call("GET", "/tasks", &cookie, Value::Null).await.0), (200, 401));
    assert_eq!(call("GET", "/tasks", &new.unwrap(), Value::Null).await.0, 200);
    for want in [403, 403, 403, 403, 403, 429] {
        assert_eq!(call("POST", "/login", "", json!({"password": "wrong"})).await.0, want);
    }
}

// ---- 更新 ----

async fn offline_update_checks_signature_version_and_contents() {
    let w = World::new(&[]).await;
    let try_ = async |bytes: Vec<u8>| crate::update::guarded(&w.app, crate::update::install_offline(&w.app,
        futures_util::stream::iter([Ok::<_, std::io::Error>(bytes)]))).await.map_err(|e| format!("{e:#}"));
    let e = |r: Result<(), String>| r.unwrap_err();
    assert!(e(try_(pack("1.1.0", 2, &[])).await).contains("签名"));
    assert!(e(try_(pack("1.0.0", 1, &[])).await).contains("不高于"));
    assert!(e(try_(pack("1.1.0", 1, &[("evil", b"x")])).await).contains("意外的文件"));
    assert!(e(try_(b"not a tar".to_vec()).await).contains("解压"));
    let good = pack("1.1.0", 1, &[]);
    assert!(try_(good[..good.len() / 2].to_vec()).await.is_err());
    assert!(!w.dir.path().join("pending.json").exists() && w.app.exit.borrow().is_none());

    try_(good).await.unwrap();
    assert_eq!(fs::read_to_string(w.dir.path().join("pending.json")).unwrap(), r#"{"version":"1.1.0"}"#);
    assert!(Manifest::verify_dir(&w.dir.path().join("versions/1.1.0"), &w.app.updater.keys).is_ok());
    assert_eq!(*w.app.exit.borrow(), Some(bundle::EXIT_UPDATE));
}

async fn online_update_downloads_and_verifies_models() {
    let model = b"new model".to_vec();
    let hash = hex(&<sha2::Sha256 as sha2::Digest>::digest(&model));
    let dir = tempfile::tempdir().unwrap();
    let bytes = pack_with("1.2.0", 1, &[], [("m.onnx".to_owned(), hash.clone())].into(), dir.path());
    let read = |f: &str| fs::read(dir.path().join(f)).unwrap();
    let served: Arc<Mutex<HashMap<String, Vec<u8>>>> = Arc::new(Mutex::new([
        ("latest/download/manifest.json".into(), read(MANIFEST)), ("latest/download/manifest.sig".into(), read(SIGNATURE)),
        ("download/v1.2.0/bundle.tar.gz".into(), bytes), (format!("download/v1.2.0/{hash}"), b"tampered!".to_vec()),
    ].into()));
    let files = served.clone();
    let base = listen(Router::new().route("/{*path}", get(async move |UrlPath(p): UrlPath<String>| {
        files.lock().unwrap().get(&p).cloned().ok_or(StatusCode::NOT_FOUND)
    }))).await;

    let data = tempfile::tempdir().unwrap();
    let app = World::open(data.path(), Some(base)).await;
    app.updater.check(&app.db).await.unwrap();
    assert_eq!(app.updater.state.lock().unwrap().available.as_ref().unwrap().version, Version(1, 2, 0));
    let install = async || crate::update::guarded(&app, crate::update::install_online(&app, Version(1, 2, 0))).await;
    assert!(install().await.unwrap_err().to_string().contains("模型文件已损坏"));
    assert!(!data.path().join("pending.json").exists() && !data.path().join("models").join(&hash).exists());
    served.lock().unwrap().insert(format!("download/v1.2.0/{hash}"), model);
    install().await.unwrap();
    assert!(data.path().join("models").join(&hash).exists() && data.path().join("pending.json").exists());

    served.lock().unwrap().insert("latest/download/manifest.sig".into(), "00".repeat(64).into());
    assert!(app.updater.check(&app.db).await.is_err(), "伪造的更新信息不能采信");
}

}

fn client() -> reqwest::Client {
    #[allow(deprecated)]
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    reqwest::Client::builder().tls_backend_preconfigured(rustls::ClientConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions().unwrap()
        .with_root_certificates(rustls::RootCertStore::empty()).with_no_client_auth()).no_proxy().build().unwrap()
}

fn key(n: u8) -> SigningKey {
    SigningKey::from_bytes(&[n; 32])
}

fn pack(version: &str, signer: u8, extra: &[(&str, &[u8])]) -> Vec<u8> {
    pack_with(version, signer, extra, BTreeMap::new(), tempfile::tempdir().unwrap().path())
}

fn pack_with(version: &str, signer: u8, extra: &[(&str, &[u8])], models: BTreeMap<String, String>, dir: &Path) -> Vec<u8> {
    for f in [SERVER, RUNTIME] {
        fs::write(dir.join(f), format!("{f} {version}")).unwrap();
    }
    let files = [SERVER, RUNTIME].map(|f| (f.to_owned(), sha256_file(&dir.join(f)).unwrap())).into();
    let m = Manifest { version: version.parse().unwrap(), launcher_api: LAUNCHER_API, schema: db::SCHEMA, files, models, notes: "说明".into() };
    let raw = serde_json::to_vec(&m).unwrap();
    fs::write(dir.join(SIGNATURE), hex(&key(signer).sign(&raw).to_bytes())).unwrap();
    fs::write(dir.join(MANIFEST), raw).unwrap();
    for (name, data) in extra {
        fs::write(dir.join(name), data).unwrap();
    }
    let mut tar = tar::Builder::new(flate2::write::GzEncoder::new(vec![], flate2::Compression::fast()));
    tar.append_dir_all(".", dir).unwrap();
    tar.into_inner().unwrap().finish().unwrap()
}
