mod api;
mod app;
mod auth;
mod db;
mod duplicates;
mod engine;
mod nas;
mod paths;
mod review;
mod settings;
mod suggest;
mod sync;
#[cfg(test)]
mod tests;
mod update;
mod web;
mod worker;
mod writer;

use std::env;
use std::net::Ipv4Addr;
use std::sync::Arc;
use std::time::Duration;

use anyhow::{Context, Result};
use app::App;
use bundle::{EXIT_UPDATE, Manifest};
use tokio::signal::unix::{SignalKind, signal};
use tokio::time::timeout;

fn main() -> Result<()> {
    let mut args = env::args().skip(1);
    if args.next().as_deref() == Some("worker") {
        return worker::main(args.next().context("缺少线程数")?.parse()?);
    }
    // SAFETY: 只影响之后新建文件的权限。数据库里有照片特征和密码摘要，不给其他用户读
    unsafe { libc::umask(0o077) };
    // SAFETY: 此时还没有其他线程。大块内存（主要是图片）用完立即还给系统，否则查重后会多占几十 MB
    #[cfg(target_env = "gnu")]
    unsafe { libc::mallopt(libc::M_MMAP_THRESHOLD, 256 * 1024) };
    // N100 只有 4 核，两个线程足够，也更省内存
    let code = tokio::runtime::Builder::new_multi_thread().worker_threads(2).max_blocking_threads(8).enable_all().build()?.block_on(serve())?;
    std::process::exit(code)
}

async fn serve() -> Result<i32> {
    let current = env!("CARGO_PKG_VERSION").parse()?;
    let keys = bundle::parse_keys(include_str!("../../../keys/update.pub"))?;
    // 发布仓库在编译时写入，形如 owner/repo
    let releases = option_env!("UPDATE_REPO").filter(|r| !r.is_empty()).map(|r| format!("https://github.com/{r}/releases"));
    let launcher_api = env::var("LAUNCHER_API").ok().and_then(|v| v.parse().ok()).unwrap_or(0);
    let updater = update::Updater::new(releases, keys, launcher_api, current);
    let manifest = Manifest::read_trusted(&paths::bundle()).ok();
    let app = Arc::new(App::open(paths::data(), manifest.as_ref(), updater).await?);

    let port: u16 = env::var("PORT").ok().and_then(|p| p.parse().ok()).unwrap_or(8787);
    let listener = tokio::net::TcpListener::bind((Ipv4Addr::UNSPECIFIED, port)).await.context("端口无法使用")?;
    tokio::spawn(engine::Scanner::new(app.clone(), Box::<worker::Subprocess>::default()).run());
    tokio::spawn(engine::write_loop(app.clone()));
    tokio::spawn(engine::daily_loop(app.clone()));
    let web = tokio::spawn(axum::serve(listener, api::router(app.clone())).with_graceful_shutdown(api::exiting(app.clone())).into_future());

    let mut term = signal(SignalKind::terminate())?;
    let mut exit = app.exit.subscribe();
    let code = tokio::select! {
        _ = term.recv() => { app.exit.send_replace(Some(0)); 0 }
        code = exit.wait_for(|v| v.is_some()) => code.ok().and_then(|c| *c).unwrap_or(0),
    };
    let _ = timeout(Duration::from_secs(2), web).await;
    // 等正在进行的写入完成；来不及也没关系，重启后会核对并补写。
    // 收到停止信号时启动器只等 8 秒，更新时可以多等一会。
    let _busy = timeout(Duration::from_secs(if code == EXIT_UPDATE { 60 } else { 4 }), app.nas_busy.lock()).await;
    app.db.close().await;
    Ok(code)
}
