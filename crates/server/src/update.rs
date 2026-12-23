//! 应用内更新：检查、下载、校验、交给启动器切换。
//!
//! 发布物：`manifest.json`、`manifest.sig`、`bundle.tar.gz`（内含前两者和程序文件），以及以 SHA-256 命名的模型文件。
//! 离线包就是 `bundle.tar.gz`，可以另外带上 `models/<sha256>`。
//! 下载来源不需要可信，一切以签名为准。

use std::collections::HashSet;
use std::fs::{self, File};
use std::io::Write;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::Duration;

use anyhow::{Context, Result, bail, ensure};
use bundle::{EXIT_UPDATE, MANIFEST, Manifest, RUNTIME, SERVER, SIGNATURE, VerifyingKey, Version, sha256_file, write_atomic};
use futures_util::{Stream, StreamExt};
use serde::Serialize;
use serde_json::{Value, json};

use crate::app::App;
use crate::db::{self, Db, SCHEMA};
use crate::settings::Settings;

const MAX_BUNDLE: u64 = 1 << 30;

pub struct Updater {
    /// 发布页地址，如 `https://github.com/<owner>/<repo>/releases`；为空表示未配置
    pub base: Option<String>,
    pub keys: Vec<VerifyingKey>,
    /// 启动器支持的接口版本
    pub launcher_api: u32,
    pub current: Version,
    pub state: Mutex<State>,
}

#[derive(Clone, Default, Serialize)]
pub struct State {
    pub available: Option<Available>,
    pub checked_at: Option<i64>,
    pub check_error: Option<String>,
    pub installing: bool,
    /// 已下载 / 总字节数（总数未知时为 0）
    pub progress: (u64, u64),
    pub install_error: Option<String>,
}

#[derive(Clone, Serialize)]
pub struct Available {
    pub version: Version,
    pub notes: String,
    /// 需要先更新镜像
    pub needs_image: bool,
}

impl Updater {
    pub fn new(base: Option<String>, keys: Vec<VerifyingKey>, launcher_api: u32, current: Version) -> Self {
        Self { base, keys, launcher_api, current, state: Mutex::default() }
    }

    pub async fn check(&self, db: &Db) -> Result<()> {
        let result = self.fetch_latest(db).await;
        let mut s = self.state.lock().unwrap();
        s.checked_at = Some(db::now());
        s.check_error = result.as_ref().err().map(|e| format!("{e:#}"));
        s.available = result?.filter(|m| m.version > self.current)
            .map(|m| Available { version: m.version, notes: m.notes, needs_image: m.launcher_api > self.launcher_api });
        Ok(())
    }

    async fn fetch_latest(&self, db: &Db) -> Result<Option<Manifest>> {
        let Some(base) = &self.base else { return Ok(None) };
        let web = Web::new(db).await?;
        let raw = web.small(&format!("{base}/latest/download/{MANIFEST}")).await?;
        let sig = web.small(&format!("{base}/latest/download/{SIGNATURE}")).await?;
        Ok(Some(Manifest::verify(&raw, std::str::from_utf8(&sig)?, &self.keys)?))
    }

    /// 删除已保留版本都不再使用的模型
    pub fn prune_models(&self, data: &Path) {
        let mut used: HashSet<String> = Manifest::read_trusted(&crate::paths::bundle()).map(|m| m.models.into_values().collect()).unwrap_or_default();
        for v in fs::read_dir(data.join("versions")).into_iter().flatten().flatten() {
            used.extend(Manifest::read_trusted(&v.path()).map(|m| m.models.into_values().collect::<Vec<_>>()).unwrap_or_default());
        }
        if self.state.lock().unwrap().installing {
            return;
        }
        for f in fs::read_dir(data.join("models")).into_iter().flatten().flatten() {
            if !used.contains(f.file_name().to_string_lossy().as_ref()) {
                let _ = fs::remove_file(f.path());
            }
        }
    }
}

struct Web {
    http: reqwest::Client,
    mirror: String,
}

impl Web {
    async fn new(db: &Db) -> Result<Self> {
        let s = db.call(|c| Settings::load(c)).await?;
        #[allow(deprecated)] // 与 fnos 一样使用 ring，避免再引入一套加密库
        let provider = std::sync::Arc::new(rustls::crypto::ring::default_provider());
        let roots = rustls::RootCertStore { roots: webpki_roots::TLS_SERVER_ROOTS.to_vec() };
        let tls = rustls::ClientConfig::builder_with_provider(provider).with_safe_default_protocol_versions()?
            .with_root_certificates(roots).with_no_client_auth();
        let mut b = reqwest::Client::builder().tls_backend_preconfigured(tls).user_agent("fn-album-anime")
            .connect_timeout(Duration::from_secs(15)).read_timeout(Duration::from_secs(60)).no_proxy();
        if !s.proxy.is_empty() {
            b = b.proxy(reqwest::Proxy::all(&s.proxy).context("代理地址无效")?);
        }
        Ok(Self { http: b.build()?, mirror: s.mirror })
    }

    async fn get(&self, url: &str) -> Result<reqwest::Response> {
        let r = self.http.get(format!("{}{url}", self.mirror)).send().await.map_err(|e| anyhow::anyhow!("无法连接更新服务器：{}", e.without_url()))?;
        ensure!(r.status().is_success(), "更新服务器返回 HTTP {}", r.status().as_u16());
        Ok(r)
    }

    async fn small(&self, url: &str) -> Result<Vec<u8>> {
        let mut stream = self.get(url).await?.bytes_stream();
        let mut out = vec![];
        while let Some(chunk) = stream.next().await {
            out.extend_from_slice(&chunk?);
            ensure!(out.len() <= 1 << 20, "更新信息过大");
        }
        Ok(out)
    }
}

/// 把数据流写入文件，同时更新进度。
pub async fn save_stream<B: AsRef<[u8]>, E: std::error::Error + Send + Sync + 'static>(
    app: &App, path: &Path, total: u64, stream: impl Stream<Item = Result<B, E>>,
) -> Result<()> {
    let mut stream = std::pin::pin!(stream);
    let (mut f, mut got) = (File::create(path)?, 0);
    while let Some(chunk) = stream.next().await {
        let chunk = chunk.context("传输中断")?;
        got += chunk.as_ref().len() as u64;
        ensure!(got <= MAX_BUNDLE, "文件过大");
        tokio::task::block_in_place(|| f.write_all(chunk.as_ref()))?;
        app.updater.state.lock().unwrap().progress = (got, total);
    }
    ensure!(total == 0 || got == total, "下载不完整");
    f.sync_all()?;
    Ok(())
}

fn temp(app: &App) -> Result<PathBuf> {
    let dir = app.data.join("tmp");
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir)?;
    Ok(dir)
}

/// 占用安装状态，防止同时安装两个；结束时记录错误。
pub async fn guarded(app: &App, work: impl Future<Output = Result<()>>) -> Result<()> {
    {
        let mut s = app.updater.state.lock().unwrap();
        ensure!(!s.installing, "正在安装更新");
        (s.installing, s.install_error, s.progress) = (true, None, (0, 0));
    }
    let result = work.await;
    let _ = fs::remove_dir_all(app.data.join("tmp"));
    if let Err(e) = &result {
        {
            let mut s = app.updater.state.lock().unwrap();
            (s.installing, s.install_error) = (false, Some(format!("{e:#}")));
        }
        app.event("error", format!("安装更新失败：{e:#}")).await;
    }
    result
}

/// 在线安装用户看到的那个版本。
pub async fn install_online(app: &App, version: Version) -> Result<()> {
    let base = app.updater.base.clone().context("没有配置发布地址")?;
    let web = Web::new(&app.db).await?;
    let release = format!("{base}/download/v{version}");
    let file = temp(app)?.join("bundle.tar.gz");
    let r = web.get(&format!("{release}/bundle.tar.gz")).await?;
    save_stream(app, &file, r.content_length().unwrap_or(0), r.bytes_stream()).await?;
    let (dir, m) = tokio::task::block_in_place(|| unpack(app, &file))?;
    ensure!(m.version == version, "下载到的版本是 {}，不是 {version}", m.version);
    for hash in missing_models(app, &dir, &m) {
        let to = dir.join("models").join(&hash);
        let r = web.get(&format!("{release}/{hash}")).await?;
        save_stream(app, &to, r.content_length().unwrap_or(0), r.bytes_stream()).await?;
    }
    activate(app, &dir, &m).await
}

/// 安装用户上传的离线包（已存到临时目录）。
pub async fn install_offline<B: AsRef<[u8]>, E: std::error::Error + Send + Sync + 'static>(
    app: &App, stream: impl Stream<Item = Result<B, E>>,
) -> Result<()> {
    let file = temp(app)?.join("bundle.tar.gz");
    save_stream(app, &file, 0, stream).await?;
    let (dir, m) = tokio::task::block_in_place(|| unpack(app, &file))?;
    ensure!(missing_models(app, &dir, &m).is_empty(), "这个版本需要新的模型，但离线包里没有");
    activate(app, &dir, &m).await
}

fn is_hash(s: &str) -> bool {
    s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit())
}

/// 解压到临时目录并完整校验。只接受已知的文件名，忽略压缩包里的权限和链接。
fn unpack(app: &App, file: &Path) -> Result<(PathBuf, Manifest)> {
    let dir = file.with_file_name("unpacked");
    fs::create_dir_all(dir.join("models"))?;
    let mut tar = tar::Archive::new(flate2::read::GzDecoder::new(File::open(file)?));
    let mut total = 0;
    for entry in tar.entries().context("更新包无法解压")? {
        let mut entry = entry.context("更新包无法解压")?;
        if entry.header().entry_type().is_dir() {
            continue;
        }
        let name = entry.path()?.to_string_lossy().trim_start_matches("./").to_owned();
        let known = [MANIFEST, SIGNATURE, SERVER, RUNTIME].contains(&name.as_str()) || name.strip_prefix("models/").is_some_and(is_hash);
        ensure!(known && entry.header().entry_type().is_file(), "更新包里有意外的文件：{name}");
        total += entry.size();
        ensure!(total <= MAX_BUNDLE, "更新包过大");
        let mut out = File::create(dir.join(&name))?;
        std::io::copy(&mut entry, &mut out).context("更新包无法解压")?;
        out.sync_all()?;
    }
    let m = Manifest::verify_dir(&dir, &app.updater.keys)?;
    ensure!(m.launcher_api <= app.updater.launcher_api, "这个版本需要先更新 Docker 镜像");
    ensure!(m.version > app.updater.current, "更新包版本 {} 不高于当前的 {}", m.version, app.updater.current);
    fs::set_permissions(dir.join(SERVER), fs::Permissions::from_mode(0o755))?;
    Ok((dir, m))
}

fn missing_models(app: &App, dir: &Path, m: &Manifest) -> Vec<String> {
    let seed = std::env::var_os("SEED_DIR").and_then(|d| Manifest::read_trusted(Path::new(&d)).ok());
    m.models.iter().filter(|(name, hash)| {
        !dir.join("models").join(hash).exists() && !app.data.join("models").join(hash).exists()
            && seed.as_ref().and_then(|s| s.models.get(*name)) != Some(hash)
    }).map(|(_, hash)| hash.clone()).collect()
}

async fn activate(app: &App, dir: &Path, m: &Manifest) -> Result<()> {
    tokio::task::block_in_place(|| -> Result<()> {
        let models = app.data.join("models");
        fs::create_dir_all(&models)?;
        for hash in m.models.values() {
            let from = dir.join("models").join(hash);
            if from.exists() {
                ensure!(&sha256_file(&from)? == hash, "模型文件已损坏");
                fs::rename(from, models.join(hash))?;
            }
        }
        fs::remove_dir_all(dir.join("models"))?;
        let to = app.data.join("versions").join(m.version.to_string());
        fs::create_dir_all(to.parent().context("路径无效")?)?;
        let _ = fs::remove_dir_all(&to); // 只可能是之前安装失败的同一版本
        fs::rename(dir, &to)?;
        Ok(())
    })?;
    switch(app, m.version).await
}

/// 请启动器切换版本，然后退出。启动器负责备份数据库和失败回退。
async fn switch(app: &App, version: Version) -> Result<()> {
    write_atomic(&app.data.join("pending.json"), json!({"version": version}).to_string().as_bytes())?;
    app.event("info", format!("正在切换到 {version}")).await;
    app.exit.send_replace(Some(EXIT_UPDATE));
    Ok(())
}

fn launcher_state(app: &App) -> Value {
    fs::read(app.data.join("launcher.json")).ok().and_then(|r| serde_json::from_slice(&r).ok()).unwrap_or_default()
}

/// 可以手动退回的版本。旧程序必须认识现在的数据库结构。
pub fn rollback_target(app: &App) -> Option<Version> {
    let state = launcher_state(app);
    let seed = std::env::var_os("SEED_DIR").and_then(|d| Manifest::read_trusted(Path::new(&d)).ok());
    let kept = state["previous"].as_str().and_then(|v| Manifest::verify_dir(&app.data.join("versions").join(v), &app.updater.keys).ok());
    // 没有上一个版本，说明之前用的是镜像自带的
    kept.or(seed).filter(|m| m.schema == SCHEMA && m.version < app.updater.current).map(|m| m.version)
}

pub async fn rollback(app: &App) -> Result<()> {
    match tokio::task::block_in_place(|| rollback_target(app)) {
        Some(v) => switch(app, v).await,
        None => bail!("没有可以退回的版本"),
    }
}

pub fn report(app: &App) -> Value {
    json!({
        "current": app.updater.current, "configured": app.updater.base.is_some(),
        "state": app.updater.state.lock().unwrap().clone(),
        "rollback": tokio::task::block_in_place(|| rollback_target(app)),
        "last_failure": launcher_state(app)["failure"],
    })
}
