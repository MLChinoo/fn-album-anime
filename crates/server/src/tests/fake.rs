//! 模拟的飞牛服务和假的识别程序。

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::sync::{Arc, Mutex};

use axum::extract::{Path, Query, State};
use axum::http::{StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use fnos::Endpoint;
use futures_util::future::BoxFuture;
use recognize::{Analysis, BBox, FEATURE_LEN, Person};
use serde_json::{Value, json};

use crate::app::App;
use crate::settings::Settings;
use crate::worker::{Analyzer, Reply, WorkerError};

// ---- 模拟飞牛 ----

#[derive(Default)]
pub struct FakeNas {
    pub albums: BTreeMap<i64, BTreeSet<i64>>,
    /// 相册名，默认“角色N”
    pub names: HashMap<i64, String>,
    /// 相册封面的地址，默认没有封面
    pub covers: HashMap<i64, &'static str>,
    /// 拒绝新建相册的原因
    pub refuse: Option<&'static str>,
    /// 照片 id → 图片内容（交给假识别程序解读）
    pub photos: BTreeMap<i64, String>,
    pub kinds: HashMap<i64, &'static str>,
    /// 照片日期，默认 2026:01:01
    pub days: HashMap<i64, &'static str>,
    pub writes: Vec<(i64, Vec<i64>)>,
    /// 真正的图片内容，查重用
    pub pictures: HashMap<i64, Vec<u8>>,
    /// 原图的宽、高、字节数
    pub sizes: HashMap<i64, (i64, i64, i64)>,
    pub live: HashSet<i64>,
    /// 改动类请求的先后顺序
    pub log: Vec<String>,
    /// 回收站里的照片
    pub bin: BTreeMap<i64, String>,
    /// 报告成功但实际没写
    pub lie: bool,
    pub reject_writes: bool,
    pub unauthorized: bool,
    pub image_down: bool,
    /// 还没有缩略图的照片
    pub no_thumb: HashSet<i64>,
    /// 整个图库被读了几遍
    pub reads: usize,
    /// 照做了，但回应没有送到
    pub lose_reply: bool,
}

pub type Fake = Arc<Mutex<FakeNas>>;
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

pub async fn fake_nas() -> (Fake, Endpoint) {
    let fake = Fake::default();
    let app = Router::new()
        .route("/p/api/v1/album/list", get(async |State(n): State<Fake>| {
            let n = n.lock().unwrap();
            good(json!({"list": n.albums.iter().map(|(id, p)| json!({"albumId": id, "albumName": album_name(&n, *id), "photoCount": p.len(), "posterUrl": n.covers.get(id).unwrap_or(&"")})).collect::<Vec<_>>()}))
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
        .route("/p/api/v1/recycle-bin/{action}", post(async |State(n): State<Fake>, Path(action): Path<String>, Json(b): Json<Value>| {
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
        .route("/img/{id}", get(async |State(n): State<Fake>, Path(id): Path<i64>| {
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

pub async fn listen(app: Router) -> String {
    let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", l.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(l, app).await.unwrap() });
    url
}

// ---- 假的识别程序 ----

/// 图片内容如 `1:0.05 2:0.15`：画了角色 1 和 2，数字越大越不像本人。
/// 特殊内容：`real` 实拍，后面可以再写人物；`bad` 坏图，`crash` 让识别程序崩溃。
#[derive(Clone, Default)]
pub struct FakeAnalyzer(pub Arc<Mutex<Vec<String>>>, pub Arc<Mutex<Option<(Arc<App>, Settings)>>>);

/// 与角色 n 的标准形象距离恰为 d 的单位向量
pub fn feature(n: usize, d: f32) -> Vec<f32> {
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
