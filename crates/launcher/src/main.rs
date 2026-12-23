//! 容器入口。选择要运行的版本、守护 server、安装更新，失败时自动回退。
//!
//! 它属于镜像，改动必须让用户重新拉取镜像，所以只做这些事，其余都放在 server 里。

mod process;
mod state;

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};
use std::{env, fs, thread};

use anyhow::{Context, Result, ensure};
use bundle::{EXIT_UPDATE, Manifest, VerifyingKey, Version, write_atomic};
use process::{Exit, Server};
use state::{Failure, Paths, Source, State, Trial};

const TICK: Duration = Duration::from_millis(500);
const HEALTH_EVERY: Duration = Duration::from_secs(30);
/// 连续这么多次没有响应就重启 server
const HEALTH_FAILURES: u32 = 5;

struct Launcher {
    paths: Paths,
    state: State,
    seed: Version,
    keys: Vec<VerifyingKey>,
    port: u16,
    trial_time: Duration,
    stop: Arc<AtomicBool>,
}

fn keys() -> Result<Vec<VerifyingKey>> {
    #[cfg(feature = "test-keys")]
    if let Ok(k) = env::var("TEST_KEYS") {
        return bundle::parse_keys(&k);
    }
    bundle::parse_keys(include_str!("../../../keys/update.pub"))
}

fn env_or<T: std::str::FromStr>(name: &str, default: T) -> T {
    env::var(name).ok().and_then(|v| v.parse().ok()).unwrap_or(default)
}

fn main() -> Result<()> {
    let port = env_or("PORT", 8787);
    // 供 Docker HEALTHCHECK 使用
    if env::args().nth(1).as_deref() == Some("health") {
        std::process::exit(if process::health(port).is_some() { 0 } else { 1 });
    }
    let data = PathBuf::from(env::var("DATA_DIR").unwrap_or_else(|_| "/data".into()));
    let seed_dir = PathBuf::from(env::var("SEED_DIR").unwrap_or_else(|_| "/app/bundle".into()));
    process::drop_privileges(&data, env_or("PUID", 1000), env_or("PGID", 1000))?;

    let stop = Arc::new(AtomicBool::new(false));
    for s in [signal_hook::consts::SIGTERM, signal_hook::consts::SIGINT] {
        signal_hook::flag::register(s, stop.clone())?;
    }
    let paths = Paths::new(data, seed_dir);
    let seed = Manifest::read_trusted(&paths.seed).context("镜像自带的程序不完整")?.version;
    let state = State::load(&paths.state());
    Launcher {
        paths, state, seed, port, stop,
        keys: keys()?,
        trial_time: Duration::from_secs(env_or("TRIAL_SECONDS", 60)),
    }.run()
}

impl Launcher {
    fn stopping(&self) -> bool {
        self.stop.load(Ordering::Relaxed)
    }

    fn save(&self) -> Result<()> {
        write_atomic(&self.paths.state(), &serde_json::to_vec_pretty(&self.state)?)
    }

    fn run(mut self) -> Result<()> {
        // 上次试运行没有结论（断电或容器被停）：按失败处理，回到旧版本
        if let Some(trial) = self.state.trial.take() {
            self.rollback(trial, "试运行期间被中断")?;
        }
        let mut backoff = Duration::from_secs(1);
        while !self.stopping() {
            let started = Instant::now();
            let exit = match self.next_trial() {
                Some(target) => self.try_version(target)?,
                None => {
                    let source = self.usable();
                    log(&format!("启动 {}", self.version(source)));
                    let server = self.spawn(source)?;
                    self.supervise(server)
                }
            };
            match exit {
                Exit::Stopped => break,
                Exit::Code(EXIT_UPDATE) => backoff = Duration::from_secs(1),
                exit => {
                    if started.elapsed() > Duration::from_secs(60) {
                        backoff = Duration::from_secs(1);
                    }
                    log(&format!("server 意外退出（{exit}），{} 秒后重启", backoff.as_secs()));
                    self.sleep(backoff);
                    backoff = (backoff * 2).min(Duration::from_secs(60));
                }
            }
        }
        log("已停止");
        Ok(())
    }

    fn sleep(&self, time: Duration) {
        let end = Instant::now() + time;
        while Instant::now() < end && !self.stopping() {
            thread::sleep(TICK.min(time));
        }
    }

    fn version(&self, source: Source) -> Version {
        match source {
            Source::Seed => self.seed,
            Source::Data(v) => v,
        }
    }

    /// 当前应运行的版本；文件损坏时依次退到上一个版本、镜像自带版本。
    fn usable(&self) -> Source {
        // current 为空表示正在用镜像自带版本，此时 previous 只供手动退回
        let Some(current) = self.state.current else { return Source::Seed };
        for v in [Some(current), self.state.previous].into_iter().flatten() {
            match self.check(v) {
                Ok(_) => return Source::Data(v),
                Err(e) => log(&format!("版本 {v} 不可用：{e:#}")),
            }
        }
        Source::Seed
    }

    fn check(&self, v: Version) -> Result<Manifest> {
        let m = Manifest::verify_dir(&self.paths.version(v), &self.keys)?;
        ensure!(m.version == v, "版本号与目录不符");
        Ok(m)
    }

    /// 需要试运行的新版本：用户请求的更新，或镜像换新后自带的更高版本。
    fn next_trial(&mut self) -> Option<Source> {
        let pending = self.paths.pending();
        if let Ok(raw) = fs::read(&pending) {
            let _ = fs::remove_file(&pending); // 先删，避免坏请求导致反复尝试
            match serde_json::from_slice::<state::Pending>(&raw) {
                // 退回到镜像自带版本时，数据目录里没有它
                Ok(p) if p.version == self.seed && !self.paths.version(p.version).exists() => return Some(Source::Seed),
                Ok(p) => return Some(Source::Data(p.version)),
                Err(e) => log(&format!("忽略无效的更新请求：{e}")),
            }
        }
        let new_image = self.state.seed_seen != Some(self.seed);
        if new_image {
            let first_run = self.state.seed_seen.is_none();
            self.state.seed_seen = Some(self.seed);
            if let Err(e) = self.save() {
                log(&format!("无法保存状态：{e:#}"));
            }
            let newer = self.state.current.is_none_or(|c| self.seed > c);
            if !first_run && newer {
                return Some(Source::Seed);
            }
        }
        None
    }

    /// 备份数据库后试运行；在时限内没有恢复健康就回退。
    fn try_version(&mut self, target: Source) -> Result<Exit> {
        let version = self.version(target);
        if let Source::Data(v) = target
            && let Err(e) = self.check(v)
        {
            log(&format!("拒绝安装 {v}：{e:#}"));
            self.state.failure = Some(Failure { version, reason: format!("{e:#}") });
            self.save()?;
            return Ok(Exit::Code(EXIT_UPDATE));
        }
        log(&format!("试运行 {version}"));
        let trial = Trial { version, backup: format!("before-{version}") };
        state::backup_db(&self.paths, &trial.backup)?;
        self.state.trial = Some(trial.clone());
        self.save()?;

        let mut server = self.spawn(target)?;
        let deadline = Instant::now() + self.trial_time;
        let reason = loop {
            if self.stopping() {
                server.stop();
                return Ok(Exit::Stopped); // trial 记录还在，下次启动会回退
            }
            if let Some(exit) = server.poll() {
                break format!("启动后退出（{exit}）");
            }
            if process::health(self.port) == Some(version) {
                self.commit(target)?;
                return Ok(self.supervise(server));
            }
            if Instant::now() > deadline {
                break "没有在时限内启动完成".into();
            }
            thread::sleep(TICK);
        };
        server.stop();
        self.state.trial = None;
        self.rollback(trial, &reason)?;
        Ok(Exit::Code(EXIT_UPDATE))
    }

    fn commit(&mut self, target: Source) -> Result<()> {
        let old = self.state.current;
        self.state.trial = None;
        self.state.failure = None;
        match target {
            Source::Data(v) if old != Some(v) => (self.state.current, self.state.previous) = (Some(v), old),
            Source::Data(_) => {}
            Source::Seed => (self.state.current, self.state.previous) = (None, old),
        }
        self.save()?;
        log(&format!("已切换到 {}", self.version(target)));
        let keep: Vec<_> = [self.state.current, self.state.previous].into_iter().flatten().collect();
        state::remove_other_versions(&self.paths, &keep);
        Ok(())
    }

    fn rollback(&mut self, trial: Trial, reason: &str) -> Result<()> {
        log(&format!("{} 更新失败：{reason}，恢复旧版本和数据库", trial.version));
        // 先恢复再清除 trial：若在此时断电，下次会重做，结果相同
        state::restore_db(&self.paths, &trial.backup)?;
        self.state.failure = Some(Failure { version: trial.version, reason: reason.into() });
        self.save()
    }

    fn spawn(&self, source: Source) -> Result<Server> {
        let dir = match source {
            Source::Seed => self.paths.seed.clone(),
            Source::Data(v) => self.paths.version(v),
        };
        Server::spawn(&dir, &self.paths, self.port)
    }

    fn supervise(&self, mut server: Server) -> Exit {
        let (mut checked, mut failures) = (Instant::now(), 0);
        loop {
            if self.stopping() {
                server.stop();
                return Exit::Stopped;
            }
            if let Some(exit) = server.poll() {
                server.stop(); // 清理可能残留的 worker
                return exit;
            }
            if checked.elapsed() > HEALTH_EVERY {
                checked = Instant::now();
                failures = if process::health(self.port).is_some() { 0 } else { failures + 1 };
                if failures >= HEALTH_FAILURES {
                    server.stop();
                    return Exit::Hung;
                }
            }
            thread::sleep(TICK);
        }
    }
}

fn log(message: &str) {
    println!("[launcher] {message}");
}
