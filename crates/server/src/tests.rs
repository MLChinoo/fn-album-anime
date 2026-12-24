//! 用模拟的飞牛服务和假的识别程序，走完整流程。

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::fs;
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::sync::{Arc, Mutex};

use axum::extract::{Path as UrlPath, Query, State};
use axum::http::{StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use image::{Rgb, RgbImage, imageops};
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
use crate::{api, db, duplicates, writer};

// ---- 模拟飞牛 ----

#[derive(Default)]
struct FakeNas {
    albums: BTreeMap<i64, BTreeSet<i64>>,
    /// 相册名，默认“角色N”
    names: HashMap<i64, String>,
    /// 拒绝新建相册的原因
    refuse: Option<&'static str>,
    /// 照片 id → 图片内容（交给假识别程序解读）
    photos: BTreeMap<i64, String>,
    kinds: HashMap<i64, &'static str>,
    /// 照片日期，默认 2026:01:01
    days: HashMap<i64, &'static str>,
    writes: Vec<(i64, Vec<i64>)>,
    /// 真正的图片内容，查重用
    pictures: HashMap<i64, Vec<u8>>,
    /// 原图的宽、高、字节数
    sizes: HashMap<i64, (i64, i64, i64)>,
    live: HashSet<i64>,
    /// 改动类请求的先后顺序
    log: Vec<String>,
    /// 回收站里的照片
    bin: BTreeMap<i64, String>,
    /// 报告成功但实际没写
    lie: bool,
    reject_writes: bool,
    unauthorized: bool,
    image_down: bool,
    /// 还没有缩略图的照片
    no_thumb: HashSet<i64>,
    /// 整个图库被读了几遍
    reads: usize,
    /// 照做了，但回应没有送到
    lose_reply: bool,
}

type Fake = Arc<Mutex<FakeNas>>;
type Q = Query<HashMap<String, String>>;

fn photo(n: &FakeNas, id: i64) -> Value {
    let (w, h, size) = n.sizes.get(&id).copied().unwrap_or_default();
    let url = if n.no_thumb.contains(&id) { String::new() } else { format!("/img/{id}") };
    json!({"id": id, "photoUUID": format!("u{id}"), "width": w, "height": h, "fileSize": size, "isLive": i64::from(n.live.contains(&id)), "category": "photo", "fileType": n.kinds.get(&id).unwrap_or(&"jpeg"),
        "fileName": format!("{id}.jpg"), "dateTime": format!("{} 00:{:02}:{:02}", n.days.get(&id).unwrap_or(&"2026:01:01"), id / 60, id % 60),
        "additional": {"thumbnail": {"mUrl": url, "sUrl": url}}})
}

fn album_name(n: &FakeNas, id: i64) -> String {
    n.names.get(&id).cloned().unwrap_or_else(|| format!("角色{id}"))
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
            good(json!({"list": n.albums.iter().map(|(id, p)| json!({"albumId": id, "albumName": album_name(&n, *id), "photoCount": p.len()})).collect::<Vec<_>>()}))
        }))
        .route("/p/api/v1/album/photos", get(async |State(n): State<Fake>, q: Q| {
            let n = n.lock().unwrap();
            page(n.albums[&q["album_id"].parse().unwrap()].iter().copied().collect(), &n, &q)
        }))
        .route("/p/api/v1/gallery/timeline", get(async |State(n): State<Fake>| good(json!({"list": [{"year": 2026, "itemCount": n.lock().unwrap().photos.len()}]}))))
        .route("/p/api/v1/gallery/getList", get(async |State(n): State<Fake>, q: Q| {
            let mut n = n.lock().unwrap();
            n.reads += usize::from(q["offset"] == "0");
            page(n.photos.keys().copied().collect(), &n, &q)
        }))
        .route("/p/api/v1/gallery/addTo/album", post(async |State(n): State<Fake>, Json(b): Json<Value>| {
            let mut n = n.lock().unwrap();
            let (album, ids) = (b["album_id"].as_i64().unwrap(), b["ids"].as_array().unwrap().iter().map(|i| i.as_i64().unwrap()).collect::<Vec<_>>());
            assert_eq!(b["album_name"], album_name(&n, album));
            n.writes.push((album, ids.clone()));
            n.log.push(format!("加入{album}:{ids:?}"));
            if n.reject_writes {
                return Json(json!({"code": 500, "msg": "写入被拒绝"})).into_response();
            }
            if !n.lie {
                n.albums.get_mut(&album).unwrap().extend(ids);
            }
            good(Value::Null)
        }))
        .route("/p/api/v1/album/create", post(async |State(n): State<Fake>, Json(b): Json<Value>| {
            let mut n = n.lock().unwrap();
            let name = b["album_name"].as_str().unwrap().to_owned();
            if let Some(why) = n.refuse {
                return Json(json!({"code": 4014, "msg": why})).into_response();
            }
            assert!(!n.albums.keys().any(|a| album_name(&n, *a) == name), "重复创建");
            let (id, ids) = (n.albums.keys().max().unwrap() + 1, b["ids"].as_array().unwrap().iter().map(|i| i.as_i64().unwrap()).collect::<BTreeSet<_>>());
            n.log.push(format!("新建{name}:{ids:?}"));
            n.names.insert(id, name);
            n.albums.insert(id, ids);
            good(json!({"albumId": id}))
        }))
        .route("/big/o/{uuid}", get(async || ([(header::CONTENT_TYPE, "image/png")], "original")))
        .route("/heic/o/{uuid}", get(async || ([(header::CONTENT_TYPE, "image/heic")], "original")))
        .route("/p/api/v1/recycle-bin/{action}", post(async |State(n): State<Fake>, UrlPath(action): UrlPath<String>, Json(b): Json<Value>| {
            let mut n = n.lock().unwrap();
            if n.reject_writes {
                return Json(json!({"code": 500, "msg": "没有权限"})).into_response();
            }
            n.log.push(format!("{action}:{}", b["ids"]));
            if n.lie {
                return good(Value::Null);
            }
            for id in b["ids"].as_array().unwrap().iter().map(|i| i.as_i64().unwrap()) {
                let FakeNas { photos, bin, .. } = &mut *n;
                let (from, to) = if action == "add" { (photos, bin) } else { assert_eq!(action, "restore"); (bin, photos) };
                let x = from.remove(&id).unwrap();
                to.insert(id, x);
            }
            if n.lose_reply { StatusCode::BAD_GATEWAY.into_response() } else { good(Value::Null) }
        }))
        .route("/img/{id}", get(async |State(n): State<Fake>, UrlPath(id): UrlPath<i64>| {
            let n = n.lock().unwrap();
            if n.image_down {
                return StatusCode::BAD_GATEWAY.into_response();
            }
            let bytes = n.pictures.get(&id).cloned().unwrap_or_else(|| n.photos[&id].clone().into_bytes());
            ([(header::CONTENT_TYPE, "image/jpeg")], bytes).into_response()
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
/// 特殊内容：`real` 实拍，后面可以再写人物；`bad` 坏图，`crash` 让识别程序崩溃。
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
            let text = String::from_utf8(image.to_vec()).unwrap_or_else(|_| "real".into()); // 查重测试用的是真图片
            self.0.lock().unwrap().push(text.clone());
            let change = self.1.lock().unwrap().take();
            if let Some((app, s)) = change {
                app.db.tx(move |c| s.save(c)).await.unwrap();
            }
            match text.as_str() {
                "bad" => Ok(Reply::BadImage("坏图".into())),
                "crash" => Err(WorkerError::Crashed(anyhow::anyhow!("崩溃"))),
                t if t.starts_with("real") => Ok(Reply::Done(Analysis { anime: 0.1, people: parse(t.strip_prefix("real ").unwrap_or("300:0")) })),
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

    async fn assign(&self, photos: &'static [i64], albums: &'static [i64], name: &str) -> Result<(i64, usize, bool), &'static str> {
        let name = name.to_owned();
        self.app.db.tx(move |c| crate::review::assign(c, photos, albums, &name)).await.unwrap()
    }

    async fn photo(&self, photo: i64, albums: &'static [i64]) -> Option<i64> {
        self.app.db.tx(move |c| crate::review::decide_photo(c, photo, albums)).await.unwrap()
    }
}

/// 接近真实图库的数据：2.3 万张照片，大多是范围外的旧照片，或相册里用不着识别的；130 个角色相册，多数很小、凑不够参考图。
/// 编号从 10001 开始：先是 110 个小相册（各 15 张），再是 20 个大相册（各 540 张），然后是未归类的新照片和旧照片。
const FULL_SIZE: &str = "
WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i+1 FROM n WHERE i<130)
    INSERT INTO albums (id, name, photo_count, enabled) SELECT 1000+i, '相册'||i, iif(i<=110, 15, 540), 1 FROM n;
WITH RECURSIVE n(i) AS (SELECT 0 UNION ALL SELECT i+1 FROM n WHERE i<23299)
    INSERT INTO photos (id, uuid, name, kind, taken, m_url, s_url) SELECT 10001+i, 'u'||i, i||'.jpg', 'jpeg', iif(i<13000, 2025, 2018)||':01:01 00:00:00', 'm', 's' FROM n;
INSERT INTO members SELECT 1001+(id-10001)/15, id FROM photos WHERE id BETWEEN 10001 AND 11650;
INSERT INTO members SELECT 1111+(id-11651)/540, id FROM photos WHERE id BETWEEN 11651 AND 22450;
UPDATE photos SET scan='done', anime=0.9, people=1 WHERE id BETWEEN 10001 AND 11650 OR id BETWEEN 11651 AND 22450 AND (id-11651)%540<40 OR id BETWEEN 22451 AND 23000;
INSERT INTO photo_info SELECT id, 1000, 1000, 1000, 0 FROM photos WHERE id>10000;
INSERT INTO cache.prints SELECT id, uuid, x'00', 1 FROM photos WHERE m_url<>'';
INSERT INTO dup_done SELECT id FROM photos;
INSERT INTO dup_pairs SELECT id, id+1, 'same', 1, 1 FROM photos WHERE id BETWEEN 10001 AND 10400 AND id%2=1;
";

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
    assert_eq!(w.tiers().await, "1=high 2=maybe 3=unknown 4=unknown 5=maybe 6=high 7=high 8=unknown");
    assert_eq!(w.proposals().await, "1>1 2>2 5>3 6>1 6>2 7>1");
    assert_eq!(w.analyzed.0.lock().unwrap().iter().filter(|t| *t == "9:0").count(), 1, "不启用的相册不应识别");
    assert!(w.written().is_empty(), "未经确认不能写入");
    w.write_all().await;
    assert!(w.written().is_empty(), "未经确认不能写入");
}

async fn every_photo_in_range_is_listed() {
    // 1、2 像实拍；3 人物太小；4 坏图；6 都不像；7 是 HEIC；8 不在日期范围内
    let mut w = World::new(&[
        (1, "real"), (2, "real 1:0.05"), (3, "1:0.05:0.01"), (4, "bad"), (6, "1:0.4"), (7, "real"), (8, "real"),
    ]).await;
    {
        let mut n = w.nas.lock().unwrap();
        n.kinds.insert(7, "HEIC");
        n.days.insert(8, "2020:01:01");
        n.photos.insert(5, "1:0.05".into()); // 刚上传，还没有缩略图
        n.no_thumb.insert(5);
    }
    let set = async |w: &World, skip_camera: bool| {
        let s = Settings { skip_camera, since: Some("2025-01-01".into()), ..Default::default() };
        w.app.db.tx(move |c| { s.save(c)?; crate::suggest::derive_all(c, &s) }).await.unwrap();
    };
    let list = async |w: &World, why: &'static str| {
        let (l, n) = w.app.db.call(move |c| Ok((crate::review::list(c, "unknown", why, 0, 60)?, crate::review::summary(c)?))).await.unwrap();
        assert_eq!(*if why.is_empty() { &n["unknown"] } else { &n["why"][why] }, l.len());
        l.iter().map(|p| p["id"].to_string()).collect::<Vec<_>>().join(" ")
    };
    set(&w, true).await;
    w.sync().await;
    // 2 足够像，进待确认，但不进高把握
    assert_eq!(w.tiers().await, "1=unknown 2=maybe 3=unknown 4=unknown 5=unknown 6=unknown");
    assert_eq!(list(&w, "").await, "6 5 4 3 1");
    assert_eq!(list(&w, "failed").await, "5 4");
    assert_eq!((list(&w, "real").await, list(&w, "small").await, list(&w, "other").await), ("1".into(), "3".into(), "6".into()));
    let small = w.app.db.call(|c| crate::review::list(c, "unknown", "small", 0, 60)).await.unwrap();
    assert_eq!(small[0]["people"][0]["candidates"][0]["album_id"], 1, "太小的人物也给出候选");
    assert_eq!(w.app.db.call(|c| crate::suggest::count_unsorted(c, &Settings::load(c)?)).await.unwrap(), (6, 0), "没有缩略图的不算待识别");
    assert!(w.photo(4, &[2]).await.is_some(), "读不出来的也能手动处理");

    // 缩略图生成后自动识别
    w.nas.lock().unwrap().no_thumb.clear();
    w.sync().await;
    assert_eq!(w.tiers().await, "1=unknown 2=maybe 3=unknown 5=high 6=unknown");
    // 相机格式跟随设置，关掉、再打开都立即生效
    set(&w, false).await;
    w.scan().await;
    assert_eq!(w.tiers().await, "1=unknown 2=maybe 3=unknown 5=high 6=unknown 7=unknown");
    set(&w, true).await;
    assert_eq!(w.tiers().await, "1=unknown 2=maybe 3=unknown 5=high 6=unknown");
}

async fn photos_hidden_by_older_versions_come_back() {
    let mut w = World::new(&[(1, "real 1:0.05"), (2, "1:0.05:0.01"), (3, "bad")]).await;
    w.scan().await;
    assert_eq!(w.tiers().await, "1=maybe 2=unknown 3=unknown");
    // 0.2.1：判成实拍的没有检测人物，三张都不显示
    w.sql("DELETE FROM people WHERE photo_id=1; UPDATE photos SET people=0 WHERE id=1; UPDATE photos SET tier=NULL").await;
    let before = w.analyzed.0.lock().unwrap().len();
    w.app = World::open(w.dir.path(), None).await;
    assert_eq!(w.tiers().await, "2=unknown 3=unknown", "启动时立即显示");
    w.scanner = Scanner::new(w.app.clone(), Box::new(w.analyzed.clone()));
    w.scan().await;
    assert_eq!(w.tiers().await, "1=maybe 2=unknown 3=unknown");
    assert_eq!(w.analyzed.0.lock().unwrap().len(), before + 1, "只补扫缺少的");
}

async fn photos_removed_from_albums_come_back() {
    let mut w = World::new(&[(1, "1:0.05"), (2, "1:0.05 2:0.06"), (3, "2:0.05"), (4, "1:0.05")]).await;
    w.scan().await;
    w.group(1, &[1, 2, 4], &[]).await;
    w.photo(3, &[9]).await.unwrap();
    w.write_all().await;
    w.sync().await;
    assert_eq!(w.tiers().await, "2=high");
    {
        let mut n = w.nas.lock().unwrap();
        n.albums.get_mut(&1).unwrap().retain(|p| ![1, 2].contains(p)); // 移出相册
        n.albums.remove(&9);                                         // 相册被删
    }
    w.sync().await;
    // 不再建议刚被移出的角色，也不建议用户否定过的（3 当初没选角色 2）；900 原本就在被删的相册里
    assert_eq!((w.tiers().await, w.proposals().await), ("1=unknown 2=high 3=unknown 900=unknown".into(), "2>2".into()));
    // 可以再次加入；还没写入时同步，不能当成被移出
    w.photo(1, &[1]).await.unwrap();
    w.sync().await;
    assert_eq!(w.tiers().await, "2=high 3=unknown 900=unknown");
    w.write_all().await;
    w.sync().await;
    assert!(w.nas.lock().unwrap().albums[&1].contains(&1));
    assert_eq!(w.tiers().await, "2=high 3=unknown 900=unknown");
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
        let l = w.app.db.call(|c| crate::review::list(c, "maybe", "", 0, 60)).await.unwrap();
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
        w.app.db.tx(move |c| crate::review::ignore(c, ids)).await.unwrap();
    }
    let list = async |w: &World| {
        let (l, n) = w.app.db.call(|c| Ok((crate::review::list(c, "ignored", "", 0, 60)?, crate::review::summary(c)?["ignored"].clone()))).await.unwrap();
        assert_eq!(n, l.len());
        l.iter().map(|p| p["id"].to_string()).collect::<Vec<_>>().join(" ")
    };
    assert_eq!(list(&w).await, "3 1 2", "最近忽略的在前");
    // 用户在飞牛里自己归类后，不再列出
    w.nas.lock().unwrap().albums.get_mut(&9).unwrap().insert(3);
    w.sync().await;
    assert_eq!(list(&w).await, "1 2");
    assert_eq!(w.app.db.tx(|c| crate::review::unignore(c, &[1, 2, 4, 999])).await.unwrap(), 2);
    assert_eq!(w.tiers().await, "1=high 2=unknown 4=unknown", "回到原来的分档");
    assert_eq!(list(&w).await, "");
}

async fn new_characters_get_an_album_after_the_undo_window() {
    let mut w = World::new(&[(1, "5:0"), (2, "5:0.02"), (3, "5:0.03"), (4, "1:0.05 5:0.4"), (5, "6:0")]).await;
    w.scan().await;
    assert_eq!(w.tiers().await, "1=unknown 2=unknown 3=unknown 4=high 5=unknown");
    // 撤销后不留下任何东西
    let (batch, count, new) = w.assign(&[1, 2], &[], "新人").await.unwrap();
    assert_eq!((count, new, w.tiers().await), (2, true, "3=unknown 4=high 5=unknown".into()));
    assert!(matches!(writer::step(&w.app.db, &w.app.nas.photos().unwrap(), 30).await.unwrap(), writer::Step::Idle), "撤销时间内不创建");
    assert_eq!(w.app.db.tx(move |c| crate::review::undo(c, batch)).await.unwrap(), (2, 0));
    assert_eq!((w.tiers().await, w.text("SELECT id AS x FROM albums WHERE id<0").await), ("1=unknown 2=unknown 3=unknown 4=high 5=unknown".into(), String::new()));
    w.write_all().await;
    assert!(w.log().is_empty());

    // 先后两次输入同一个名字，只建一个相册；多人图可以同时加入已有的角色；其间的同步不影响
    assert_eq!(w.assign(&[1], &[], " 新人 ").await.unwrap().1, 1);
    w.sync().await;
    assert_eq!(w.assign(&[4], &[1], "新人").await.unwrap().1, 1);
    assert_eq!(w.text("SELECT name AS x FROM albums WHERE gone=0 ORDER BY id").await, "角色1 角色2 角色3 角色9", "建好之前不出现在相册列表里");
    w.write_all().await;
    assert_eq!(w.log(), ["新建新人:{1, 4}", "加入1:[4]"]);
    assert_eq!(w.text("SELECT id||name||enabled||gone||photo_count AS x FROM albums WHERE name='新人'").await, "10新人102");
    assert_eq!(w.text("SELECT photo_id||'>'||album_id||state AS x FROM writes ORDER BY 1").await, "1>10done 4>10done 4>1done");

    // 新相册立即作为参考，同一角色的其他照片得到建议；再次输入名字时直接加入
    w.app.refs_dirty.store(true, Relaxed);
    w.scan().await;
    assert_eq!((w.tiers().await, w.proposals().await), ("2=maybe 3=maybe 5=unknown".into(), "2>10 3>10".into()));
    assert_eq!(w.assign(&[2], &[], "新人").await.unwrap().2, false);
    w.write_all().await;
    assert_eq!(w.log().last().unwrap(), "加入10:[2]");
    w.sync().await;
    assert_eq!(w.tiers().await, "3=maybe 5=unknown");

    for name in ["", "  ", "a\nb", &"长".repeat(41)] {
        assert!(w.assign(&[5], &[], name).await.is_err());
    }
    assert!(w.assign(&[1, 999], &[], "别人").await.is_err(), "已处理过的照片");
    assert_eq!(w.text("SELECT id AS x FROM albums WHERE id<0").await, "");
}

async fn new_albums_survive_crashes_and_refusals() {
    let mut w = World::new(&[(1, "5:0"), (2, "6:0"), (3, "1:0.05")]).await;
    w.scan().await;
    // 飞牛已经建好，程序没来得及记录就退出：重启后不重复创建
    w.assign(&[1], &[], "甲").await.unwrap();
    {
        let mut n = w.nas.lock().unwrap();
        n.names.insert(20, "甲".into());
        n.albums.insert(20, BTreeSet::new());
    }
    w.write_all().await;
    assert_eq!(w.log(), ["加入20:[1]"]);
    // 名字被拒绝：不反复重试，放回审核，其他写入照常
    w.nas.lock().unwrap().refuse = Some("名称不可用");
    w.assign(&[2], &[], "乙").await.unwrap();
    w.group(1, &[3], &[]).await;
    w.write_all().await;
    assert_eq!((w.tiers().await, w.log().last().unwrap().as_str()), ("2=unknown".into(), "加入1:[3]"));
    assert_eq!(w.text("SELECT message AS x FROM events WHERE level='error'").await, "飞牛没有创建相册「乙」：名称不可用。照片已放回审核，可以换个名字");
    assert_eq!(w.text("SELECT id AS x FROM albums WHERE id<0").await, "");
    // 连不上时保留，恢复后继续
    w.nas.lock().unwrap().refuse = None;
    w.assign(&[2], &[], "丙").await.unwrap();
    w.nas.lock().unwrap().unauthorized = true;
    engine::write_step(&w.app).await.unwrap();
    assert_eq!(w.text("SELECT state AS x FROM writes WHERE photo_id=2").await, "queued");
}

async fn recycling_needs_a_listed_photo_and_can_be_undone() {
    let mut w = World::new(&[(1, "1:0.05"), (2, "1:0.15"), (3, "2:0.4"), (4, "1:0.05 2:0.06")]).await;
    w.scan().await;
    w.app.db.tx(|c| crate::review::ignore(c, &[3])).await.unwrap();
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
    let c = w.app.db.tx(|c| crate::review::ignore(c, &[3])).await.unwrap();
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
    assert_eq!(w.tiers().await, "1=unknown 2=unknown 3=high", "认不了的也要列出来");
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

/// 网页和后台会反复执行的查询，在真实规模的图库里也必须很轻。数的是 SQLite 执行的步数，不受机器快慢影响。
async fn repeated_queries_stay_cheap_in_a_full_size_library() {
    let mut w = World::new(&[]).await;
    w.scan().await;
    w.sql(FULL_SIZE).await;
    w.settings(|s| (s.since, s.find_duplicates) = (Some("2025-01-01".into()), true)).await;
    let steps = Arc::new(AtomicU64::new(0));
    let count = steps.clone();
    w.app.db.call(move |c| Ok(c.progress_handler(100, Some(move || { count.fetch_add(100, Relaxed); false }))?)).await.unwrap();

    let url = listen(api::router(w.app.clone())).await;
    let r = client().post(format!("{url}/api/setup")).header("content-type", "application/json").body(json!({"password": "long enough"}).to_string()).send().await.unwrap();
    let cookie = r.headers()["set-cookie"].to_str().unwrap().split(';').next().unwrap().to_owned();
    let mut slow = vec![];
    for path in ["/state", "/tasks", "/albums", "/review", "/review/photos?tier=unknown", "/duplicates", "/duplicates/groups?tier=same", "/settings", "/events", "/writes", "/update"] {
        steps.store(0, Relaxed);
        assert_eq!(client().get(format!("{url}/api{path}")).header("cookie", &cookie).send().await.unwrap().status().as_u16(), 200, "{path}");
        slow.push((path, steps.load(Relaxed)));
    }
    steps.store(0, Relaxed);
    assert_eq!(w.scanner.step().await.unwrap(), Next::Idle);
    slow.push(("后台检查一次", steps.load(Relaxed)));
    println!("{slow:?}");
    slow.retain(|(_, n)| *n > 3_000_000); // 现在最多约 170 万，即把全部照片数两三遍
    assert!(slow.is_empty(), "太慢：{slow:?}");
}

/// 与真实图库同等规模。手动运行：cargo test --release -p server -- --ignored --nocapture
#[ignore]
async fn full_size_library() {
    let w = World::new(&[]).await;
    w.sql(FULL_SIZE).await;
    w.settings(|s| s.since = Some("2025-01-01".into())).await;
    let app = &w.app;
    app.db.tx(|c| {
        for id in c.prepare("SELECT id FROM photos WHERE scan='done' AND id>10000")?.query_map([], |r| r.get::<_, i64>(0))?.collect::<Result<Vec<_>, _>>()? {
            let f = feature((id % 113 + 1) as usize, (id % 17) as f32 / 100.0);
            c.execute("INSERT INTO people (photo_id,bbox,area,score,feature) VALUES (?,'[]',0.3,0.9,?)", (id, db::feature_blob(&f)))?;
        }
        Ok(())
    }).await.unwrap();
    macro_rules! time {
        ($what:literal, $e:expr) => {{ let t = std::time::Instant::now(); let r = $e; println!("{}：{:?}", $what, t.elapsed()); r }};
    }
    let refs = time!("载入参考库", app.db.call(|c| crate::suggest::References::load(c, &Settings::load(c)?)).await.unwrap());
    time!("全部重排", crate::suggest::rank_all(&app.db, Arc::new(refs)).await.unwrap());
    time!("重新推导", app.db.tx(|c| crate::suggest::derive_all(c, &Settings::load(c)?)).await.unwrap());
    time!("取下一张参考图", app.db.call(|c| crate::suggest::reference_work(c, &Settings::load(c)?)).await.unwrap());
    time!("取下一张待识别", app.db.call(|c| crate::suggest::next_unsorted(c, &Settings::load(c)?)).await.unwrap());
    time!("统计未归类", app.db.call(|c| crate::suggest::count_unsorted(c, &Settings::load(c)?)).await.unwrap());
    let summary = time!("审核概况", app.db.call(|c| crate::review::summary(c)).await.unwrap());
    time!("逐张列表", app.db.call(|c| crate::review::list(c, "maybe", "", 0, 60)).await.unwrap());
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
    for (url, want) in [("/big/m/u1", 200), ("/heic/m/u1", 415), ("/img/1", 400)] {
        w.app.db.call(move |c| Ok(c.execute("UPDATE photos SET m_url=? WHERE id=1", [url])?)).await.unwrap();
        let (code, _, image) = call("GET", "/photos/1/o", &cookie, Value::Null).await;
        assert_eq!((code, code != 200 || &image[..] == b"original"), (want, true));
    }
    assert_eq!(call("POST", "/review/assign", "", json!({"ids": [1], "name": "甲"})).await.0, 401);
    assert_eq!(call("POST", "/review/assign", &cookie, json!({"ids": [1], "name": " "})).await.0, 409);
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

// ---- 查重 ----

/// 随机色块放大成的图，编号不同画面就不同
fn picture(seed: u64) -> RgbImage {
    let mut x = seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1;
    let mut next = || { x ^= x << 13; x ^= x >> 7; x ^= x << 17; (x >> 32) as u8 };
    imageops::resize(&RgbImage::from_fn(9, 12, |_, _| Rgb([next(), next(), next()])), 360, 480, imageops::FilterType::CatmullRom)
}

fn png(i: &RgbImage) -> Vec<u8> {
    let mut out = std::io::Cursor::new(vec![]);
    i.write_to(&mut out, image::ImageFormat::Png).unwrap();
    out.into_inner()
}

fn smaller(i: &RgbImage) -> RgbImage {
    imageops::resize(i, 180, 240, imageops::FilterType::Triangle)
}

fn edited(i: &RgbImage) -> RgbImage {
    let mut i = i.clone();
    imageops::replace(&mut i, &RgbImage::from_pixel(50, 50, Rgb([255, 0, 255])), 200, 300);
    i
}

fn cropped(i: &RgbImage) -> RgbImage {
    imageops::crop_imm(i, 20, 20, 320, 430).to_image()
}

impl World {
    /// 1–4 未归类，100 等在相册里；每张图都不同，除了 `same` 指定的
    async fn with_pictures(same: &[(i64, RgbImage)]) -> Self {
        let w = Self::new(&[(1, "1:0.4"), (2, "1:0.4"), (3, "1:0.4"), (4, "1:0.4")]).await;
        {
            let mut n = w.nas.lock().unwrap();
            let ids: Vec<i64> = n.photos.keys().copied().collect();
            n.pictures = ids.iter().map(|&id| (id, png(&picture(id as u64)))).collect();
            n.pictures.extend(same.iter().map(|(id, i)| (*id, png(i))));
            // 编号越大分辨率越高，质量排序就是编号从大到小
            n.sizes = ids.iter().map(|&id| (id, (1000 + id, 1000, 5000))).collect();
        }
        w.app.sync_now.store(true, Relaxed);
        w.sql("UPDATE photos SET scan='done', anime=0.1; UPDATE albums SET enabled=0 WHERE id<>1").await; // 不测识别
        w.settings(|s| s.find_duplicates = true).await;
        w
    }

    async fn settings(&self, f: impl FnOnce(&mut Settings) + Send + 'static) {
        self.app.db.tx(move |c| { let mut s = Settings::load(c)?; f(&mut s); s.save(c) }).await.unwrap();
    }

    /// 形如 `same:101,2 different:101,3`，每组第一张是建议保留的
    async fn duplicates(&self) -> String {
        let all = self.app.db.call(|c| duplicates::groups(c, &Settings::load(c)?)).await.unwrap();
        let mut out: Vec<String> = all.iter().map(|g| format!("{}:{}", g.tier, g.photos.iter().map(|p| p.id.to_string()).collect::<Vec<_>>().join(","))).collect();
        out.sort();
        out.join(" ")
    }

    async fn resolve(&self, choices: &[(&[i64], &[i64])]) -> Result<(i64, usize), &'static str> {
        let choices: Vec<_> = choices.iter().map(|(p, r)| duplicates::Choice { photos: p.to_vec(), remove: r.to_vec() }).collect();
        self.app.db.tx(move |c| duplicates::resolve(c, &choices)).await.unwrap()
    }

    /// 反复执行写入和删除，直到没有事做
    async fn work(&self) {
        while engine::write_or_remove(&self.app).await.unwrap().is_zero() {}
    }

    fn log(&self) -> Vec<String> {
        self.nas.lock().unwrap().log.clone()
    }

    fn bin(&self) -> Vec<i64> {
        self.nas.lock().unwrap().bin.keys().copied().collect()
    }
}

test! {

async fn duplicates_are_found_and_sorted_by_kind() {
    let a = picture(7777);
    let mut w = World::with_pictures(&[(1, smaller(&a)), (2, a.clone()), (3, edited(&a)), (102, a.clone()), (201, cropped(&picture(202)))]).await;
    assert_eq!(w.duplicates().await, "");
    w.scan().await;
    // 几乎相同的先单独成组；与改动过的那张只由建议保留的代表。已归类的也参与
    assert_eq!(w.duplicates().await, "cropped:202,201 different:102,3 same:102,2,1");
    let all = w.app.db.call(|c| duplicates::list(c, "same", 0, 10)).await.unwrap();
    let v = serde_json::to_value(&all[0]).unwrap();
    assert_eq!((&v["photos"][0]["albums"], &v["photos"][0]["match"], &v["photos"][0]["width"]), (&json!(["角色1"]), &Value::Null, &json!(1102)));
    assert!(v["photos"][1]["match"]["score"].as_f64().unwrap() > 0.99);

    // 全部比较过后不再重复工作；新照片只和已有的比较
    let count = || w.text("SELECT count(*) AS x FROM dup_done");
    let before: i64 = count().await.parse().unwrap();
    {
        let mut n = w.nas.lock().unwrap();
        n.photos.insert(5, "1:0.4".into());
        n.pictures.insert(5, png(&smaller(&picture(3000))));
        n.photos.insert(6, "1:0.4".into());
        n.pictures.insert(6, png(&picture(103)));
        n.sizes.insert(6, (10, 10, 1));
    }
    w.sync().await;
    assert_eq!(w.text("SELECT count(*) AS x FROM dup_done").await, (before + 2).to_string());
    assert_eq!(w.duplicates().await, "cropped:202,201 different:102,3 same:102,2,1 same:103,6");
}

async fn duplicates_follow_the_scan_range() {
    let a = picture(7777);
    let mut w = World::with_pictures(&[(1, a.clone()), (2, a.clone()), (101, a.clone())]).await;
    {
        let mut n = w.nas.lock().unwrap();
        n.kinds.insert(2, "heic");
        n.days.insert(1, "2024:12:31");
    }
    w.settings(|s| s.since = Some("2025-01-01".into())).await;
    w.sync().await;
    assert_eq!(w.duplicates().await, "", "范围外和相机照片都不参与");
    assert_eq!(w.text("SELECT count(*) AS x FROM cache.prints WHERE photo_id IN (1,2)").await, "0");
    w.settings(|s| s.since = None).await;
    w.scan().await;
    assert_eq!(w.duplicates().await, "same:101,1");
    w.settings(|s| s.skip_camera = false).await;
    w.scan().await;
    assert_eq!(w.duplicates().await, "same:101,2,1");
    // 收窄后隐藏，已有结果保留
    w.settings(|s| s.since = Some("2025-01-01".into())).await;
    assert_eq!(w.duplicates().await, "same:101,2");
    // 含相机原片的不能批量处理，单独处理可以
    assert!(w.resolve(&[(&[101, 2], &[2]), (&[101, 2], &[2])]).await.is_err());
    assert!(w.resolve(&[(&[101, 2], &[2])]).await.is_ok());
}

async fn details_missing_after_an_upgrade_are_fetched_first() {
    let mut w = World::with_pictures(&[(1, picture(7777)), (2, picture(7777))]).await;
    w.scan().await;
    let before = w.duplicates().await;
    assert!(!before.is_empty());
    // 从 0.1.5 升级：没有分辨率，也不知道哪些是动态照片
    w.sql("DELETE FROM photo_info; UPDATE photos SET verdict='unknown' WHERE id=(SELECT min(id) FROM photos)").await;
    let app = World::open(w.dir.path(), None).await;
    let incomplete = async || app.db.call(|c| duplicates::summary(c)).await.unwrap()["incomplete"].clone();
    assert_eq!(incomplete().await, true);
    assert_eq!(app.db.call(|c| Ok(duplicates::groups(c, &Settings::load(c)?)?.len())).await.unwrap(), 0, "补全之前不能选择");
    assert!(app.sync_now.load(Relaxed), "不等定时同步");
    assert_eq!(w.text("SELECT count(*) AS x FROM photos WHERE verdict='unknown'").await, "0", "不再有“其他角色”标记");
    w.sync().await;
    assert_eq!((incomplete().await, w.duplicates().await), (false.into(), before));
    assert!(!World::open(w.dir.path(), None).await.sync_now.load(Relaxed));
}

async fn live_photos_are_not_deleted_in_bulk() {
    let a = picture(7777);
    let mut w = World::with_pictures(&[(1, a.clone()), (2, a.clone()), (3, picture(8888)), (4, picture(8888))]).await;
    w.nas.lock().unwrap().live.insert(1);
    w.sync().await;
    assert_eq!(w.duplicates().await, "same:2,1 same:4,3");
    assert!(w.resolve(&[(&[4, 3], &[3]), (&[2, 1], &[1])]).await.is_err());
    assert!(w.resolve(&[(&[2, 1], &[1])]).await.is_ok());
}

async fn photos_of_unknown_size_are_not_deleted_in_bulk() {
    let mut w = World::with_pictures(&[(1, picture(7777)), (2, picture(7777)), (3, picture(8888)), (4, picture(8888))]).await;
    w.nas.lock().unwrap().sizes.insert(1, (0, 0, 0));
    w.sync().await;
    assert!(w.resolve(&[(&[4, 3], &[3]), (&[2, 1], &[1])]).await.is_err());
    assert!(w.resolve(&[(&[4, 3], &[3])]).await.is_ok());
}

async fn albums_are_inherited_before_deleting() {
    let a = picture(7777);
    let mut w = World::with_pictures(&[(3, a.clone()), (4, a.clone()), (102, a.clone())]).await;
    // 未归类的 4 分辨率最高，相册里的 102 是要删的
    w.nas.lock().unwrap().sizes.insert(4, (9000, 9000, 1));
    w.sync().await;
    assert_eq!(w.duplicates().await, "same:4,102,3");
    let (_, count) = w.resolve(&[(&[4, 102, 3], &[102, 3])]).await.unwrap();
    assert_eq!((count, w.duplicates().await), (2, String::new()));
    assert!(w.log().is_empty());

    // 加入相册失败时，绝不删除
    w.nas.lock().unwrap().reject_writes = true;
    for _ in 0..6 { engine::write_or_remove(&w.app).await.unwrap(); }
    assert!(w.nas.lock().unwrap().albums[&1].contains(&102) && !w.bin().contains(&102));
    w.nas.lock().unwrap().reject_writes = false;
    w.nas.lock().unwrap().log.clear();
    w.app.db.tx(|c| writer::resume(c)).await.unwrap();
    w.sql("UPDATE removals SET state='queued', attempts=0").await;
    w.work().await;
    let log = w.log();
    assert_eq!(log[0], "加入1:[4]", "先加入相册：{log:?}");
    assert_eq!(w.bin(), [3, 102]);
    assert!(w.nas.lock().unwrap().albums[&1].contains(&4));
    // 不会重复执行；同步后也不再出现
    w.nas.lock().unwrap().albums.get_mut(&1).unwrap().remove(&102);
    w.sync().await;
    w.work().await;
    assert_eq!((w.log().len(), w.duplicates().await), (log.len(), String::new()));
}

async fn duplicate_options_can_be_turned_off() {
    let a = picture(7777);
    let mut w = World::with_pictures(&[(4, a.clone()), (102, a.clone())]).await;
    w.nas.lock().unwrap().sizes.insert(4, (9000, 9000, 1));
    w.sync().await;
    assert!(w.resolve(&[(&[4, 102], &[4, 102])]).await.unwrap_err().contains("至少要保留一张"));
    w.settings(|s| (s.keep_one, s.inherit_albums) = (false, false)).await;
    let (batch, _) = w.resolve(&[(&[4, 102], &[102])]).await.unwrap();
    assert_eq!(w.text("SELECT count(*) AS x FROM writes").await, "0", "不继承相册");
    w.app.db.tx(move |c| crate::review::undo(c, batch)).await.unwrap();
    assert_eq!(w.resolve(&[(&[4, 102], &[4, 102])]).await.unwrap().1, 2);
    w.work().await;
    assert_eq!((w.bin(), w.written()), (vec![4, 102], vec![]));
}

async fn undoing_a_deletion_never_touches_the_nas() {
    let a = picture(7777);
    let mut w = World::with_pictures(&[(4, a.clone()), (3, edited(&a)), (102, a.clone())]).await;
    w.nas.lock().unwrap().sizes.insert(4, (9000, 9000, 1));
    w.sync().await;
    let before = w.duplicates().await;
    assert_eq!(before, "different:4,3 same:4,102");
    let (batch, _) = w.resolve(&[(&[4, 102], &[102])]).await.unwrap();
    assert_eq!(duplicates::remove_step(&w.app, 30).await.unwrap(), None, "撤销时间内不执行");
    assert_eq!(w.app.db.tx(move |c| crate::review::undo(c, batch)).await.unwrap().1, 0);
    w.work().await;
    assert_eq!((w.duplicates().await, w.log().len()), (before.clone(), 0));

    // 不是重复：不再提示，也可以撤销
    let batch = w.app.db.tx(|c| duplicates::dismiss(c, &[4, 3])).await.unwrap();
    assert_eq!(w.duplicates().await, "same:4,102");
    assert_eq!(w.app.db.tx(move |c| crate::review::undo(c, batch)).await.unwrap(), (1, 0));
    assert_eq!(w.duplicates().await, before);

    // 已经删除的不能撤销
    let (batch, _) = w.resolve(&[(&[4, 102], &[102])]).await.unwrap();
    w.work().await;
    let (_, late) = w.app.db.tx(move |c| crate::review::undo(c, batch)).await.unwrap();
    assert!(late > 0 && w.bin() == [102]);
}

async fn kept_photos_are_not_asked_about_again() {
    let a = picture(7777);
    let mut w = World::with_pictures(&[(1, a.clone()), (2, a.clone()), (3, a.clone())]).await;
    w.sync().await;
    assert_eq!(w.duplicates().await, "same:3,2,1");
    w.resolve(&[(&[3, 2, 1], &[1])]).await.unwrap();
    w.work().await;
    assert_eq!((w.duplicates().await, w.bin()), (String::new(), vec![1]));
}

async fn deletion_survives_restart_and_lost_replies() {
    let a = picture(7777);
    let mut w = World::with_pictures(&[(1, a.clone()), (2, a.clone())]).await;
    w.sync().await;
    w.resolve(&[(&[2, 1], &[1])]).await.unwrap();
    // 已经删除成功，但程序在记录前退出
    w.sql("UPDATE removals SET state='working'").await;
    { let mut n = w.nas.lock().unwrap(); let x = n.photos.remove(&1).unwrap(); n.bin.insert(1, x); }
    let app = World::open(w.dir.path(), None).await;
    while engine::write_or_remove(&app).await.unwrap().is_zero() {}
    assert!(w.log().is_empty(), "不重复删除");
    assert_eq!(w.text("SELECT state||p.gone AS x FROM removals JOIN photos p ON p.id=photo_id").await, "done1");
}

async fn deletion_rereads_the_gallery_only_when_unsure() {
    let (a, b) = (picture(7777), picture(8888));
    let mut w = World::with_pictures(&[(1, a.clone()), (2, a.clone()), (3, b.clone()), (4, b.clone())]).await;
    w.sync().await;
    let reads = |w: &World| std::mem::take(&mut w.nas.lock().unwrap().reads);
    reads(&w);
    w.resolve(&[(&[2, 1], &[1])]).await.unwrap();
    w.work().await;
    assert_eq!((w.bin(), reads(&w)), (vec![1], 1), "删除后核对一遍即可");

    // 飞牛已经照做，但回应丢了：先核对，不重复提交
    w.nas.lock().unwrap().lose_reply = true;
    w.resolve(&[(&[4, 3], &[3])]).await.unwrap();
    w.work().await;
    assert_eq!(w.text("SELECT state||attempts AS x FROM removals WHERE photo_id=3").await, "queued0");
    w.work().await;
    assert_eq!((w.log().len(), w.bin(), reads(&w)), (2, vec![1, 3], 1));
    assert_eq!(w.text("SELECT state AS x FROM removals WHERE photo_id=3").await, "done");
}

async fn deletion_stops_when_it_cannot_be_right() {
    let (a, b) = (picture(7777), picture(8888));
    let mut w = World::with_pictures(&[(1, a.clone()), (2, a.clone()), (3, b.clone()), (4, b.clone())]).await;
    w.sync().await;
    // 要保留的照片消失了
    w.resolve(&[(&[2, 1], &[1])]).await.unwrap();
    w.nas.lock().unwrap().photos.remove(&2);
    w.sync().await;
    w.work().await;
    assert_eq!((w.log().len(), w.text("SELECT state AS x FROM removals").await), (0, "canceled".into()));

    // 飞牛说成功了，其实照片还在：三次后放弃，照片重新出现在查重页
    w.nas.lock().unwrap().lie = true;
    w.resolve(&[(&[4, 3], &[3])]).await.unwrap();
    for _ in 0..5 { engine::write_or_remove(&w.app).await.unwrap(); }
    assert_eq!((w.log().len(), w.duplicates().await), (3, "same:4,3".into()));
    let v = w.app.db.call(|c| duplicates::summary(c)).await.unwrap();
    assert!(v["remove_error"].as_str().unwrap().contains("仍在图库里") && v["groups"]["same"] == 1);

    // 会话失效不算照片的错，重新登录后继续
    w.nas.lock().unwrap().lie = false;
    w.nas.lock().unwrap().unauthorized = true;
    w.resolve(&[(&[4, 3], &[3])]).await.unwrap();
    engine::write_or_remove(&w.app).await.unwrap();
    assert_eq!(w.text("SELECT state||attempts AS x FROM removals WHERE photo_id=3").await, "queued0");
    w.nas.lock().unwrap().unauthorized = false;
    let url = w.nas.lock().unwrap().log.len();
    assert_eq!(url, 3);
}

async fn invalid_deletions_are_refused() {
    let (a, b, d) = (picture(7777), picture(8888), picture(9999));
    let mut w = World::with_pictures(&[(1, a.clone()), (2, a.clone()), (3, b.clone()), (4, b.clone()), (201, d.clone()), (202, edited(&d))]).await;
    w.sync().await;
    assert_eq!(w.duplicates().await, "different:202,201 same:2,1 same:4,3");
    for (why, choices) in [
        ("不同组", &[(&[2, 1, 3][..], &[3][..])][..]),
        ("没有相似照片", &[(&[203, 204], &[204])]),
        ("名单外的照片", &[(&[2, 1], &[100])]),
        ("批量里有局部不同的", &[(&[2, 1], &[1]), (&[202, 201], &[201])]),
    ] {
        assert!(w.resolve(choices).await.is_err(), "{why}");
    }
    assert_eq!(w.text("SELECT count(*) AS x FROM removals").await, "0", "一组无效则全部不生效");
    // 等待加入相册的不能删
    w.sql("INSERT INTO writes (photo_id, album_id, batch, created_at, updated_at) VALUES (1,1,9,0,0)").await;
    assert!(w.resolve(&[(&[2, 1], &[1])]).await.is_err());
    w.sql("DELETE FROM writes").await;
    assert_eq!(w.resolve(&[(&[2, 1], &[1]), (&[4, 3], &[3])]).await.unwrap().1, 2);
    assert!(w.resolve(&[(&[2, 1], &[1])]).await.is_err(), "重复提交");
}

async fn unreadable_pictures_do_not_block_the_rest() {
    let a = picture(7777);
    let mut w = World::with_pictures(&[(1, a.clone()), (2, a.clone())]).await;
    w.nas.lock().unwrap().pictures.insert(3, b"broken".to_vec());
    w.sync().await;
    assert_eq!(w.duplicates().await, "same:2,1");
    let v = w.app.db.call(|c| duplicates::summary(c)).await.unwrap();
    assert_eq!((v["failed"].clone(), v["total"].as_i64().unwrap() - 1), (json!(1), v["compared"].as_i64().unwrap()));
    // 读不到 NAS 时不怪照片
    w.sql("DELETE FROM cache.prints; DELETE FROM dup_done").await;
    w.nas.lock().unwrap().image_down = true;
    assert!(w.scanner.step().await.is_err());
    assert_eq!(w.text("SELECT count(*) AS x FROM cache.prints").await, "0");
}

async fn fingerprints_are_disposable() {
    let a = picture(7777);
    let mut w = World::with_pictures(&[(1, a.clone()), (2, a.clone()), (3, edited(&a))]).await;
    w.sync().await;
    w.app.db.tx(|c| duplicates::dismiss(c, &[2, 3])).await.unwrap();
    assert_eq!(w.duplicates().await, "same:2,1");
    w.app.db.close().await;
    // 指纹文件损坏：自动重建，用户的决定还在
    let dir = tempfile::tempdir().unwrap();
    w.app.db.call({ let to = dir.path().join("app.db"); move |c| Ok(c.execute("VACUUM INTO ?", [to.to_string_lossy()])?) }).await.unwrap();
    fs::write(dir.path().join("prints.db"), "不是数据库".repeat(1000)).unwrap();
    fs::copy(w.dir.path().join("session.json"), dir.path().join("session.json")).unwrap();
    let app = World::open(dir.path(), None).await;
    let mut scanner = Scanner::new(app.clone(), Box::new(FakeAnalyzer::default()));
    assert_eq!(app.db.call(|c| Ok(c.query_row("SELECT count(*) FROM dup_done", [], |r| r.get::<_, i64>(0))?)).await.unwrap(), 0);
    while scanner.step().await.unwrap() == Next::Again {}
    (w.app, w.scanner) = (app, scanner);
    assert_eq!(w.duplicates().await, "same:2,1");
}

}
