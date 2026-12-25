//! 网页接口的权限、应用内更新、每日维护。

use std::collections::{BTreeMap, HashMap};
use std::fs;
use std::sync::Mutex;

use axum::Router;
use axum::extract::Path as UrlPath;
use axum::http::StatusCode;
use axum::routing::get;
use bundle::{MANIFEST, Manifest, RUNTIME, SERVER, SIGNATURE, hex, sha256_file};
use ed25519_dalek::Signer;
use serde_json::{Value, json};

use super::*;
use crate::{api, db, update};

test! {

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

async fn album_cover_shows_one_person_and_where_they_are() {
    let mut w = World::new(&[]).await;
    // 最新的两张不适合：一张有两个人，一张是实拍
    w.nas.lock().unwrap().photos.extend([(107, "1:0 2:0".into()), (106, "real 1:0".into()), (105, "1:0:0.4".into())]);
    w.scan().await;
    let (url, cookie) = sign_in(&w.app).await;
    let r = client().get(format!("{url}/api/albums")).header("cookie", &cookie).send().await.unwrap().bytes().await.unwrap();
    let albums: Vec<Value> = serde_json::from_slice(&r).unwrap();
    let find = |id: i64| albums.iter().find(|a| a["id"] == id).unwrap();
    let a = find(1);
    assert_eq!((&a["cover"], &a["person"]["bbox"]), (&json!(105), &json!({"x0": 0, "y0": 0, "x1": 10, "y1": 10})));
    assert!((a["person"]["area"].as_f64().unwrap() - 0.4).abs() < 1e-6);
    // 没有识别过的相册，用最新的一张
    assert_eq!((&find(9)["cover"], &find(9)["person"]), (&json!(900), &Value::Null));
}

async fn offline_update_checks_signature_version_and_contents() {
    let w = World::new(&[]).await;
    let try_ = async |bytes: Vec<u8>| update::guarded(&w.app, update::install_offline(&w.app,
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

async fn failed_update_is_reported() {
    let w = World::new(&[]).await;
    assert!(update::report(&w.app)["last_failure"].is_null());
    fs::write(w.dir.path().join("launcher.json"), r#"{"failure":{"version":"1.1.0","reason":"启动后退出"}}"#).unwrap();
    assert_eq!(update::report(&w.app)["last_failure"]["version"], "1.1.0");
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
    let install = async || update::guarded(&app, update::install_online(&app, Version(1, 2, 0))).await;
    assert!(install().await.unwrap_err().to_string().contains("模型文件已损坏"));
    assert!(!data.path().join("pending.json").exists() && !data.path().join("models").join(&hash).exists());
    served.lock().unwrap().insert(format!("download/v1.2.0/{hash}"), model);
    install().await.unwrap();
    assert!(data.path().join("models").join(&hash).exists() && data.path().join("pending.json").exists());

    served.lock().unwrap().insert("latest/download/manifest.sig".into(), "00".repeat(64).into());
    assert!(app.updater.check(&app.db).await.is_err(), "伪造的更新信息不能采信");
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
