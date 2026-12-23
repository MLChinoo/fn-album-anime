//! 用假的 server（Python 脚本）运行真正的启动器程序。

use std::fs;
use std::net::TcpListener;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::process::{Child, Command};
use std::time::{Duration, Instant};

use bundle::{LAUNCHER_API, MANIFEST, Manifest, RUNTIME, SERVER, SIGNATURE, hex, sha256_file};
use ed25519_dalek::{Signer, SigningKey};
use serde_json::{Value, json};
use tempfile::TempDir;

/// 启动时把自己的版本追加进 app.db，这样能看出数据库有没有被恢复
const FAKE: &str = r#"#!/usr/bin/env python3
import http.server, json, os, signal, sys, time
VERSION, MODE = "@V@", "@M@"
data = os.environ["DATA_DIR"]
with open(data + "/app.db", "a") as f: f.write(VERSION + ";")
if MODE == "crash": sys.exit(1)
if MODE == "hang": time.sleep(600)
class H(http.server.BaseHTTPRequestHandler):
    def do_GET(self):
        self.send_response(200); self.end_headers()
        self.wfile.write(json.dumps({"version": VERSION}).encode())
        if self.path == "/update": self.server.leave = True
    def log_message(self, *a): pass
class S(http.server.HTTPServer): allow_reuse_address = True
s = S(("127.0.0.1", int(os.environ["PORT"])), H); s.leave = False
while not s.leave: s.handle_request()
sys.exit(75)
"#;

struct World {
    dir: TempDir,
    port: u16,
    child: Option<Child>,
}

fn key(n: u8) -> SigningKey {
    SigningKey::from_bytes(&[n; 32])
}

fn pack(dir: &Path, version: &str, mode: &str, signer: &SigningKey) {
    fs::create_dir_all(dir).unwrap();
    fs::write(dir.join(SERVER), FAKE.replace("@V@", version).replace("@M@", mode)).unwrap();
    fs::set_permissions(dir.join(SERVER), fs::Permissions::from_mode(0o755)).unwrap();
    fs::write(dir.join(RUNTIME), "x").unwrap();
    let files = [SERVER, RUNTIME].map(|f| (f.to_owned(), sha256_file(&dir.join(f)).unwrap())).into();
    let m = Manifest { version: version.parse().unwrap(), launcher_api: LAUNCHER_API, schema: 1, files, models: Default::default(), notes: String::new() };
    let raw = serde_json::to_vec(&m).unwrap();
    fs::write(dir.join(SIGNATURE), hex(&signer.sign(&raw).to_bytes())).unwrap();
    fs::write(dir.join(MANIFEST), raw).unwrap();
}

impl World {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        fs::create_dir(dir.path().join("data")).unwrap();
        pack(&dir.path().join("seed"), "1.0.0", "ok", &key(9)); // 镜像自带的不需要有效签名
        let port = TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
        let mut w = Self { dir, port, child: None };
        w.start();
        w.wait("1.0.0");
        w
    }
    fn data(&self, f: &str) -> std::path::PathBuf {
        self.dir.path().join("data").join(f)
    }
    fn start(&mut self) {
        self.child = Some(Command::new(env!("CARGO_BIN_EXE_launcher"))
            .env("DATA_DIR", self.data("")).env("SEED_DIR", self.dir.path().join("seed"))
            .env("PORT", self.port.to_string()).env("TRIAL_SECONDS", "3")
            .env("TEST_KEYS", hex(key(1).verifying_key().as_bytes()))
            .spawn().unwrap());
    }
    fn signal(&mut self, s: &str) {
        let mut c = self.child.take().unwrap();
        Command::new("kill").args([s, &c.id().to_string()]).status().unwrap();
        c.wait().unwrap();
    }
    fn get(&self, path: &str) -> Option<String> {
        let out = Command::new("curl").args(["-s", "-m", "2", &format!("http://127.0.0.1:{}{path}", self.port)]).output().unwrap();
        serde_json::from_slice::<Value>(&out.stdout).ok()?["version"].as_str().map(Into::into)
    }
    fn wait(&self, version: &str) {
        self.until(&format!("{version} 运行"), |w| w.get("/healthz").as_deref() == Some(version));
    }
    fn until(&self, what: &str, ok: impl Fn(&Self) -> bool) {
        let end = Instant::now() + Duration::from_secs(20);
        while !ok(self) {
            assert!(Instant::now() < end, "没有等到：{what}；状态 {}", self.state());
            std::thread::sleep(Duration::from_millis(100));
        }
    }
    fn state(&self) -> Value {
        fs::read(self.data("launcher.json")).ok().and_then(|r| serde_json::from_slice(&r).ok()).unwrap_or_default()
    }
    fn db(&self) -> String {
        fs::read_to_string(self.data("app.db")).unwrap()
    }
    fn request(&self, version: &str) {
        fs::write(self.data("pending.json"), json!({"version": version}).to_string()).unwrap();
        self.get("/update");
    }
    fn install(&self, version: &str, mode: &str, signer: u8) {
        pack(&self.data(&format!("versions/{version}")), version, mode, &key(signer));
        self.request(version);
    }
}

impl Drop for World {
    fn drop(&mut self) {
        if self.child.is_some() {
            self.signal("-TERM");
        }
    }
}

#[test]
fn upgrades_and_survives_restart() {
    let mut w = World::new();
    w.install("1.1.0", "ok", 1);
    w.wait("1.1.0");
    w.until("提交", |w| w.state()["current"] == "1.1.0");
    w.install("1.2.0", "ok", 1);
    w.wait("1.2.0");
    w.until("提交", |w| w.state()["current"] == "1.2.0" && w.state()["previous"] == "1.1.0");
    w.signal("-TERM");
    assert_eq!(w.get("/healthz"), None, "停止后不应残留 server");
    w.start();
    w.wait("1.2.0");
    // 第三次更新后只保留两个版本
    w.install("1.3.0", "ok", 1);
    w.wait("1.3.0");
    w.until("清理旧版本", |w| !w.data("versions/1.1.0").exists() && w.data("versions/1.2.0").exists());
    // 手动退回：重新请求仍保留的旧版本
    w.request("1.2.0");
    w.wait("1.2.0");
}

#[test]
fn crash_and_hang_roll_back_with_database() {
    let w = World::new();
    for (v, mode, why) in [("1.1.0", "crash", "退出"), ("1.2.0", "hang", "时限")] {
        let before = w.db();
        w.install(v, mode, 1);
        w.until("记录失败", |w| w.state()["failure"]["version"] == v);
        w.wait("1.0.0");
        assert!(w.state()["failure"]["reason"].as_str().unwrap().contains(why));
        assert_eq!(w.db(), format!("{before}1.0.0;"), "失败版本写入的内容应被撤销");
        assert!(w.state()["current"].is_null() && w.state()["trial"].is_null());
    }
}

#[test]
fn rejects_wrong_signature_without_running_it() {
    let w = World::new();
    w.install("1.1.0", "ok", 2);
    w.until("拒绝", |w| w.state()["failure"]["reason"].as_str().is_some_and(|r| r.contains("签名")));
    w.wait("1.0.0");
    assert!(!w.db().contains("1.1.0"));
}

#[test]
fn power_loss_during_trial_rolls_back() {
    let mut w = World::new();
    w.install("1.1.0", "hang", 1);
    w.until("开始试运行", |w| w.db().contains("1.1.0"));
    // 模拟断电：启动器和 server 都来不及清理
    w.signal("-KILL");
    Command::new("pkill").args(["-KILL", "-f", &format!("{}/versions/1.1.0/", w.data("").display())]).status().unwrap();
    w.start();
    w.wait("1.0.0");
    assert!(!w.db().contains("1.1.0"));
    assert_eq!(w.state()["failure"]["version"], "1.1.0");
}

#[test]
fn damaged_version_falls_back_and_newer_image_wins() {
    let mut w = World::new();
    w.install("1.1.0", "ok", 1);
    w.until("提交", |w| w.state()["current"] == "1.1.0");
    w.signal("-TERM");
    fs::write(w.data("versions/1.1.0/server"), "damaged").unwrap();
    w.start();
    w.wait("1.0.0");
    w.signal("-TERM");
    pack(&w.dir.path().join("seed"), "1.5.0", "ok", &key(9));
    w.start();
    w.wait("1.5.0");
    w.until("改用镜像版本", |w| w.state()["current"].is_null());
}

#[test]
fn image_version_stays_after_restart_and_can_be_returned_to() {
    let mut w = World::new();
    w.install("1.1.0", "ok", 1);
    w.until("提交", |w| w.state()["current"] == "1.1.0");
    // 手动退回镜像自带版本
    w.request("1.0.0");
    w.wait("1.0.0");
    w.until("提交", |w| w.state()["current"].is_null() && w.state()["previous"] == "1.1.0");
    // 重启后不能又跑回 previous
    w.signal("-TERM");
    w.start();
    w.wait("1.0.0");
}

#[test]
fn restarts_after_crash() {
    let w = World::new();
    Command::new("pkill").args(["-KILL", "-f", &format!("{}/seed/server", w.dir.path().display())]).status().unwrap();
    w.until("重启", |w| w.db() == "1.0.0;1.0.0;" && w.get("/healthz").is_some());
}
