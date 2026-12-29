//! 用模拟的飞牛服务和假的识别程序，走完整流程。

use std::collections::BTreeSet;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::Ordering::Relaxed;

use bundle::{LAUNCHER_API, Version};
use ed25519_dalek::SigningKey;
use fnos::{Endpoint, Session};
use tempfile::TempDir;

use crate::app::App;
use crate::engine::{self, Next, Scanner};
use crate::settings::Settings;
use crate::update::Updater;
use fake::{Fake, FakeAnalyzer, fake_nas, listen};

macro_rules! test {
    ($($(#[$attr:meta])* async fn $name:ident() $body:block)*) => {$(
        $(#[$attr])*
        #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
        async fn $name() $body
    )*};
}

mod duplicates;
mod fake;
mod review;
mod scale;
mod scan;
mod service;
mod upgrade;
mod watch;
mod writing;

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
        assert_eq!(w.scanner.step().await.unwrap(), Next::Again); // 首次扫描
        w.sql("UPDATE albums SET enabled=1 WHERE id<>9").await;
        w
    }

    async fn open(dir: &Path, base: Option<String>) -> Arc<App> {
        let mut app = App::open(dir.to_owned(), None, updater(base)).await.unwrap();
        app.undo_seconds = 0;
        Arc::new(app)
    }

    /// 重新启动程序
    async fn restart(&mut self) {
        self.app = Self::open(self.dir.path(), None).await;
        self.scanner = Scanner::new(self.app.clone(), Box::new(self.analyzed.clone()));
    }

    async fn scan(&mut self) {
        while self.scanner.step().await.unwrap() == Next::Again {}
    }

    /// 完整扫描，再识别
    async fn sync(&mut self) {
        self.scanner.watcher = Default::default();
        self.scan().await;
    }

    /// 两分钟到了：问飞牛有没有变化，再识别。返回发出的读取请求
    async fn look(&mut self) -> Vec<String> {
        self.nas.lock().unwrap().asked.clear();
        self.app.look_soon();
        self.scan().await;
        std::mem::take(&mut self.nas.lock().unwrap().asked)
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

    /// 任务页的数字，如 "27 = 20 sorted + 7 new; 识别 0/7"
    async fn counts(&self) -> String {
        let p = self.app.db.call(|c| crate::suggest::progress(c, &Settings::load(c)?)).await.unwrap();
        let places = [(p.sorted, "sorted"), (p.writing, "writing"), (p.ignored, "ignored"), (p.review, "review"), (p.new, "new")];
        assert_eq!(places.iter().map(|(n, _)| n).sum::<i64>(), p.total, "每张只算在一处");
        let list: Vec<_> = places.iter().filter(|(n, _)| *n > 0).map(|(n, place)| format!("{n} {place}")).collect();
        let skipped = if p.skipped > 0 { format!("; 跳过 {}", p.skipped) } else { String::new() };
        format!("{} = {}; 识别 {}/{}{skipped}", p.total, list.join(" + "), p.recognised, p.recognised + p.pending)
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

    async fn settings(&self, f: impl FnOnce(&mut Settings) + Send + 'static) {
        self.app.db.tx(move |c| { let mut s = Settings::load(c)?; f(&mut s); s.save(c) }).await.unwrap();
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

/// 启动网页服务，设好密码并登录。返回地址和登录凭据
async fn sign_in(app: &Arc<App>) -> (String, String) {
    let url = listen(crate::api::router(app.clone())).await;
    let r = client().post(format!("{url}/api/setup")).header("content-type", "application/json").body(r#"{"password":"long enough"}"#).send().await.unwrap();
    let cookie = r.headers()["set-cookie"].to_str().unwrap().split(';').next().unwrap().to_owned();
    (url, cookie)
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
