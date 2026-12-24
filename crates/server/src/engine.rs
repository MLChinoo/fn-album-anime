//! 后台任务：同步、识别、写入、每日维护。

use std::sync::Arc;
use std::sync::atomic::Ordering::Relaxed;
use std::time::{Duration, Instant};

use anyhow::{Result, anyhow, bail};
use fnos::{Error as NasError, Photos};
use rusqlite::params;

use crate::app::App;
use crate::db;
use crate::duplicates::{self, Finder};
use crate::settings::Settings;
use crate::suggest::{self, References};
use crate::worker::{Analyzer, Reply, WorkerError};
use crate::{sync, writer};

const MAX_ATTEMPTS: u32 = 3;
/// 连续这么多张都处理不了，多半不是图片的问题
const BAD_STREAK: u32 = 10;
const IDLE: Duration = Duration::from_secs(60);
/// 最后一次写入后多久，用新确认的照片更新参考库
const LEARN_AFTER: i64 = 600;

pub struct Scanner {
    app: Arc<App>,
    analyzer: Box<dyn Analyzer>,
    refs: Option<Arc<References>>,
    finder: Finder,
    bad_streak: u32,
}

#[derive(Debug, PartialEq)]
pub enum Next {
    Again,
    Idle,
}

impl Scanner {
    pub fn new(app: Arc<App>, analyzer: Box<dyn Analyzer>) -> Self {
        Self { app, analyzer, refs: None, finder: Finder::default(), bad_streak: 0 }
    }

    pub async fn run(mut self) {
        let (mut idle_since, mut backoff) = (None, Duration::from_secs(30));
        loop {
            let wait = match self.step().await {
                Ok(Next::Again) => {
                    (idle_since, backoff) = (None, Duration::from_secs(30));
                    self.app.status.lock().unwrap().error = None;
                    continue;
                }
                Ok(Next::Idle) => {
                    self.app.status.lock().unwrap().error = None;
                    IDLE
                }
                Err(e) => {
                    let e = format!("{e:#}");
                    let repeated = self.app.status.lock().unwrap().error.replace(e.clone()).as_ref() == Some(&e);
                    if !repeated {
                        self.app.event("error", e).await;
                    }
                    let wait = backoff;
                    backoff = (backoff * 2).min(Duration::from_secs(600));
                    wait
                }
            };
            if idle_since.get_or_insert_with(Instant::now).elapsed() + Duration::from_secs(1) >= IDLE {
                self.release();
            }
            tokio::select! {
                _ = self.app.wake.notified() => {}
                _ = tokio::time::sleep(wait) => {}
            }
        }
    }

    fn release(&mut self) {
        self.analyzer.release();
        self.refs = None;
        self.finder.release();
        #[cfg(target_env = "gnu")]
        // SAFETY: 只是让分配器把空闲内存还给系统
        unsafe { libc::malloc_trim(0) };
    }

    /// 做一件事。返回 Idle 表示暂时没事可做。
    pub async fn step(&mut self) -> Result<Next> {
        let app = self.app.clone();
        let Some(nas) = app.nas.photos() else {
            app.phase("disconnected");
            return Ok(Next::Idle);
        };
        let (s, last_sync, clock, enabled) = app.db.call(|c| Ok((
            Settings::load(c)?,
            db::get(c, "last_sync")?.unwrap_or(0i64),
            c.query_row("SELECT strftime('%H:%M','now','localtime')", [], |r| r.get::<_, String>(0))?,
            c.query_row("SELECT count(*) FROM albums WHERE enabled=1 AND gone=0", [], |r| r.get::<_, i64>(0))?,
        ))).await?;

        if app.sync_now.load(Relaxed) || db::now() >= last_sync + i64::from(s.scan_hours) * 3600 {
            self.sync(&nas).await?;
            self.finder.release(); // 照片可能已经变化
            app.sync_now.store(false, Relaxed);
            return Ok(Next::Again);
        }
        let blocked = if s.paused {
            "paused"
        } else if enabled == 0 {
            "no_albums"
        } else if !s.in_window(&clock) && !app.force.load(Relaxed) {
            "waiting"
        } else {
            ""
        };
        if !blocked.is_empty() {
            app.phase(blocked);
            return Ok(Next::Idle);
        }

        let settings = s.clone();
        if let Some(&photo) = app.db.call(move |c| suggest::reference_work(c, &settings)).await?.first() {
            app.phase("references");
            self.analyze(&nas, photo, &s).await?;
            app.refs_dirty.store(true, Relaxed);
            return Ok(Next::Again);
        }
        let learned = app.learned_at.load(Relaxed);
        if learned != 0 && db::now() - learned >= LEARN_AFTER {
            app.learned_at.store(0, Relaxed);
            app.refs_dirty.store(true, Relaxed);
        }
        if app.refs_dirty.swap(false, Relaxed) {
            self.refs = None;
            if let Err(e) = self.references(&s).await {
                app.refs_dirty.store(true, Relaxed);
                return Err(e);
            }
        }
        let settings = s.clone();
        if let Some(photo) = app.db.call(move |c| suggest::next_unsorted(c, &settings)).await? {
            app.phase("scanning");
            let start = Instant::now();
            if self.analyze(&nas, photo, &s).await? {
                app.timed(start.elapsed());
                let refs = self.references(&s).await?;
                suggest::rank_photos(&app.db, refs, vec![photo]).await?;
                app.db.tx(move |c| suggest::derive(c, photo, &Settings::load(c)?)).await?;
            }
            return Ok(Next::Again);
        }
        if s.find_duplicates {
            self.analyzer.release(); // 查重不用模型，先把内存还回去
            if self.finder.step(&app, &nas, &s).await? {
                return Ok(Next::Again);
            }
            if self.finder.release() {
                self.release(); // 刚刚做完，立即归还内存
            }
        }
        app.force.store(false, Relaxed);
        app.phase("idle");
        Ok(Next::Idle)
    }

    async fn sync(&mut self, nas: &Photos) -> Result<()> {
        let app = &self.app;
        app.phase("syncing");
        let _busy = app.nas_busy.lock().await;
        let snapshot = sync::fetch(nas).await.map_err(|e| nas_error(app, e))?;
        let changes = sync::store(&app.db, snapshot).await?;
        app.db.tx(|c| suggest::derive_all(c, &Settings::load(c)?)).await?;
        app.refs_dirty.store(true, Relaxed);
        if changes != Default::default() {
            app.event("info", format!("同步完成：新增 {} 张，移除 {} 张", changes.added, changes.removed)).await;
        }
        Ok(())
    }

    /// 载入参考库；内容与上次排序时不同则全部重排。
    async fn references(&mut self, s: &Settings) -> Result<Arc<References>> {
        if let Some(r) = &self.refs {
            return Ok(r.clone());
        }
        let db = &self.app.db;
        let settings = s.clone();
        let (refs, old) = db.call(move |c| Ok((References::load(c, &settings)?, db::get::<String>(c, "refs_key")?))).await?;
        let refs = Arc::new(refs);
        if old.as_ref() != Some(&refs.key) {
            self.app.phase("ranking");
            suggest::rank_all(db, refs.clone()).await?;
        }
        self.refs = Some(refs.clone());
        Ok(refs)
    }

    /// 不是照片的问题：退还这次计数
    async fn forgive(&self, photo: i64, error: anyhow::Error) -> Result<bool> {
        self.app.db.call(move |c| Ok(c.execute("UPDATE photos SET attempts=max(attempts-1,0) WHERE id=?", [photo])?)).await?;
        Err(error)
    }

    /// 识别一张照片，成功返回 true。只有照片自身的问题才计入它的失败次数。
    async fn analyze(&mut self, nas: &Photos, photo: i64, s: &Settings) -> Result<bool> {
        let db = self.app.db.clone();
        // 先记次数：万一这张图让整个程序崩溃，重启后不会无限重试
        let url: String = db.tx(move |c| Ok(c.query_row("UPDATE photos SET attempts=attempts+1 WHERE id=? RETURNING m_url", [photo], |r| r.get(0))?)).await?;
        let problem = match nas.image(&url).await {
            Err(e @ (NasError::Unauthorized | NasError::Network(_) | NasError::Certificate)) => return self.forgive(photo, nas_error(&self.app, e)).await,
            Err(e) => format!("无法读取缩略图：{e}"),
            Ok((image, _)) => match self.analyzer.analyze(&image, s.threads).await {
                Err(e @ WorkerError::Start(_)) => return self.forgive(photo, e.into()).await,
                Err(e) => e.to_string(),
                Ok(Reply::BadImage(e)) => format!("图片无法解码：{e}"),
                Ok(Reply::Done(a)) => {
                    let s = s.clone();
                    db.tx(move |c| suggest::store_analysis(c, photo, &a, &s)).await?;
                    self.bad_streak = 0;
                    return Ok(true);
                }
            },
        };
        let gave_up = db.tx(move |c| {
            let gave_up = c.execute("UPDATE photos SET scan='failed' WHERE id=? AND attempts>=?", params![photo, MAX_ATTEMPTS])? > 0;
            suggest::derive(c, photo, &Settings::load(c)?)?; // 认不了也要列出来
            Ok(gave_up)
        }).await?;
        if gave_up {
            self.app.event("warn", format!("照片 {photo} 无法识别，可在“未识别”里手动处理：{problem}")).await;
        }
        self.bad_streak += 1;
        if self.bad_streak >= BAD_STREAK {
            self.bad_streak = 0;
            bail!("连续 {BAD_STREAK} 张图片处理失败，稍后再试。最后一次：{problem}");
        }
        Ok(false)
    }
}

fn nas_error(app: &App, e: NasError) -> anyhow::Error {
    if matches!(e, NasError::Unauthorized) {
        app.nas.set_expired();
    }
    anyhow!(e)
}

/// 写入一批用户已确认的照片。返回下次检查前要等的时间。
pub async fn write_step(app: &App) -> Result<Duration> {
    let Some(nas) = app.nas.photos() else { return Ok(Duration::from_secs(10)) };
    let _busy = app.nas_busy.lock().await;
    Ok(match writer::step(&app.db, &nas, app.undo_seconds).await? {
        writer::Step::Idle => Duration::from_secs(5),
        writer::Step::Wrote { album, count } => {
            app.learned_at.store(db::now(), Relaxed);
            app.event("info", format!("已将 {count} 张照片加入「{album}」")).await;
            Duration::ZERO
        }
        writer::Step::Refused { album, why } => {
            app.event("error", format!("飞牛没有创建相册「{album}」：{why}。照片已放回审核，可以换个名字")).await;
            Duration::ZERO
        }
        writer::Step::Failed(e) => {
            app.event("warn", format!("写入未成功，稍后重试：{e}")).await;
            Duration::from_secs(30)
        }
        writer::Step::Stopped(e) => {
            app.event("error", format!("连续写入失败，已停止写入：{e}")).await;
            Duration::from_secs(5)
        }
        writer::Step::Unauthorized => {
            app.nas.set_expired();
            app.event("error", "飞牛会话已失效，请重新登录；未写入的照片会保留").await;
            Duration::from_secs(5)
        }
    })
}

/// 先写入相册；没有要写的，再处理用户确认过的删除。
pub async fn write_or_remove(app: &App) -> Result<Duration> {
    let wait = write_step(app).await?;
    if wait.is_zero() {
        return Ok(wait);
    }
    Ok(duplicates::remove_step(app, app.undo_seconds).await?.unwrap_or(wait))
}

pub async fn write_loop(app: Arc<App>) {
    loop {
        let wait = match write_or_remove(&app).await {
            Ok(w) => w,
            Err(e) => {
                app.event("error", format!("写入任务出错：{e:#}")).await;
                Duration::from_secs(60)
            }
        };
        tokio::time::sleep(wait).await;
    }
}

const KEEP_BACKUPS: usize = 7;

/// 启动器每次更新前都会备份，只留最近的一份。更新试运行期间，最近的正是可能要用来恢复的那份。
fn prune_update_backups(dir: &std::path::Path) -> Result<()> {
    let mut all: Vec<_> = std::fs::read_dir(dir)?.flatten().filter(|e| e.file_name().to_string_lossy().starts_with("before-"))
        .filter_map(|e| Some((std::fs::metadata(e.path().join("app.db")).ok()?.modified().ok()?, e.path()))).collect();
    all.sort();
    all.pop();
    for (_, old) in all {
        std::fs::remove_dir_all(old)?;
    }
    Ok(())
}

/// 每天一次：备份数据库、清理旧记录、检查更新。
pub async fn daily(app: &App) -> Result<()> {
    let dir = app.data.join("backups");
    prune_update_backups(&dir)?;
    let made = app.db.call(move |c| {
        let day: String = c.query_row("SELECT date('now','localtime')", [], |r| r.get(0))?;
        let path = dir.join(format!("daily-{day}.db"));
        if path.exists() {
            return Ok(false);
        }
        let tmp = dir.join("daily.tmp");
        let _ = std::fs::remove_file(&tmp);
        c.execute("VACUUM INTO ?", [tmp.to_string_lossy()])?;
        std::fs::rename(&tmp, &path)?;
        let mut all: Vec<_> = std::fs::read_dir(&dir)?.flatten().map(|e| e.path())
            .filter(|p| p.file_name().is_some_and(|n| n.to_string_lossy().starts_with("daily-"))).collect();
        all.sort();
        for old in all.iter().rev().skip(KEEP_BACKUPS) {
            std::fs::remove_file(old)?;
        }
        c.execute("DELETE FROM events WHERE id <= (SELECT max(id) FROM events) - 5000", [])?;
        c.execute("DELETE FROM logins WHERE expires_at < ?", [db::now()])?;
        Ok(true)
    }).await?;
    if made {
        app.updater.prune_models(&app.data);
        let _ = app.updater.check(&app.db).await; // 结果和错误都记录在 updater 里
    }
    Ok(())
}

pub async fn daily_loop(app: Arc<App>) {
    loop {
        if let Err(e) = daily(&app).await {
            app.event("error", format!("每日维护失败：{e:#}")).await;
        }
        tokio::time::sleep(Duration::from_secs(3600)).await;
    }
}
