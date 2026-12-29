use std::path::PathBuf;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicI64, Ordering::Relaxed};
use std::time::Duration;

use anyhow::Result;
use bundle::Manifest;
use rusqlite::Connection;
use serde::Serialize;
use tokio::sync::{Notify, Semaphore, watch};

use crate::auth::Limiter;
use crate::db::{self, Db};
use crate::nas::Nas;
use crate::settings::Settings;
use crate::update::Updater;
use crate::{suggest, writer};

pub struct App {
    pub db: Db,
    pub nas: Nas,
    pub data: PathBuf,
    pub updater: Updater,
    pub limiter: Mutex<Limiter>,
    pub pending_login: Mutex<Option<PendingLogin>>,
    /// 唤醒后台任务，立即重新检查有没有事做
    pub wake: Notify,
    /// 用户要求立即扫描：先看有没有变化，识别完新照片，再完整扫描一遍
    pub sync_now: AtomicBool,
    /// 不等两分钟，马上看飞牛有没有变化
    pub look_now: AtomicBool,
    /// 用户手动开始的，不受识别时段限制，直到这一轮完成
    pub force: AtomicBool,
    /// 参考库可能变了，需要重新载入
    pub refs_dirty: AtomicBool,
    /// 最近一次写入成功的时间；等用户告一段落再重排，免得审核时列表跳动
    pub learned_at: AtomicI64,
    /// 同步和写入互斥，也用来在退出前等写入完成
    pub nas_busy: tokio::sync::Mutex<()>,
    pub image_slots: Semaphore,
    pub status: Mutex<Status>,
    /// 收到值后以该退出码结束
    pub exit: watch::Sender<Option<i32>>,
    /// 确认后多少秒内可以撤销
    pub undo_seconds: i64,
}

/// 密码已通过，等待两步验证码
pub struct PendingLogin {
    pub endpoint: fnos::Endpoint,
    pub access_token: String,
    pub at: i64,
}

#[derive(Clone, Default, Serialize)]
pub struct Status {
    /// disconnected / scanning / no_albums / paused / waiting / references / ranking / recognising / fingerprints / comparing / idle
    pub phase: &'static str,
    pub error: Option<String>,
    /// 最近识别一张照片平均要多少秒，0 表示还不知道
    pub seconds_per_photo: f32,
    /// 上次扫描的时间，包括只问飞牛有没有变化。0 表示启动后还没有
    pub looked_at: i64,
    /// 启动以来扫描到几次变化，网页凭它判断相册要不要重新读取
    pub revision: u64,
}

/// 旧版本留下的数据改按现在的规则处理。缺少的内容（分辨率、封面等）由启动后的第一次完整扫描补全。
///
/// 每次启动都检查，不记“已经做过”：程序文件损坏时，启动器会临时改用镜像自带的旧版本，
/// 它留下的数据也要补救，否则会有照片悄悄漏掉。与真实图库同等规模时只要几十毫秒。
fn upgrade(c: &Connection) -> Result<()> {
    // 0.2.1 及以前，判成实拍的没有检测人物：重新识别
    c.execute("UPDATE photos SET scan='pending', attempts=0 WHERE scan='done' AND NOT EXISTS (SELECT 1 FROM people x WHERE x.photo_id=photos.id)", [])?;
    // 0.2.0 及以前，可以标记为“其他角色”，后来改成了新建角色：放回审核
    c.execute("UPDATE photos SET verdict=NULL, verdict_batch=NULL WHERE verdict='unknown'", [])?;
    // 分档规则可能随版本变化
    suggest::derive_all(c, &Settings::load(c)?)
}

impl App {
    pub async fn open(data: PathBuf, manifest: Option<&Manifest>, updater: Updater) -> Result<Self> {
        std::fs::create_dir_all(data.join("backups"))?;
        let db = Db::open(&data.join("app.db"))?;
        let model = manifest.and_then(|m| m.models.get(recognize::MODEL_FEATURE).cloned());
        db.tx(move |c| {
            writer::recover(c)?;
            if db::get::<String>(c, "device_id")?.is_none() {
                db::set(c, "device_id", &bundle::hex(&rand::random::<[u8; 16]>()))?;
            }
            // 换了特征模型，旧特征不能与新特征比较，需要全部重新识别
            if let Some(model) = model {
                let old: Option<String> = db::get(c, "feature_model")?;
                if old.is_some_and(|o| o != model) {
                    c.execute_batch("DELETE FROM people; DELETE FROM proposals; UPDATE photos SET scan='pending', attempts=0, tier=NULL;")?;
                }
                db::set(c, "feature_model", &model)?;
            }
            upgrade(c)
        }).await?;
        Ok(Self {
            nas: Nas::open(data.join("session.json")),
            db, data, updater,
            limiter: Mutex::default(), pending_login: Mutex::default(),
            wake: Notify::new(), sync_now: false.into(), look_now: false.into(), force: false.into(), refs_dirty: true.into(), learned_at: 0.into(),
            nas_busy: Default::default(), image_slots: Semaphore::new(8),
            status: Mutex::default(), exit: watch::Sender::new(None), undo_seconds: 30,
        })
    }

    /// 立即扫描图库
    pub fn sync_soon(&self) {
        self.sync_now.store(true, Relaxed);
        self.look_now.store(true, Relaxed);
        self.wake.notify_one();
    }

    /// 需要最新的相册和照片。连不上飞牛时不反复催促
    pub fn look_soon(&self) {
        if !self.look_now.swap(true, Relaxed) {
            self.wake.notify_one();
        }
    }

    /// 刚扫描过
    pub fn scanned(&self, changed: bool) {
        let mut status = self.status.lock().unwrap();
        status.looked_at = db::now();
        status.revision += u64::from(changed);
    }

    /// 角色相册或设置变了：重新载入参考库，并看看有没有新的事做
    pub fn refs_changed(&self) {
        self.refs_dirty.store(true, Relaxed);
        self.wake.notify_one();
    }

    pub fn phase(&self, phase: &'static str) {
        self.status.lock().unwrap().phase = phase;
    }

    /// 记下识别一张照片的用时，取滑动平均
    pub fn timed(&self, t: Duration) {
        let mean = &mut self.status.lock().unwrap().seconds_per_photo;
        *mean = if *mean == 0.0 { t.as_secs_f32() } else { *mean * 0.95 + t.as_secs_f32() * 0.05 };
    }

    /// 记录到容器日志和网页的“记录”里。
    pub async fn event(&self, level: &'static str, message: impl Into<String>) {
        let message = message.into();
        println!("[{level}] {message}");
        let _ = self.db.call(move |c| Ok(c.execute("INSERT INTO events (at, level, message) VALUES (?,?,?)", (db::now(), level, message))?)).await;
    }
}
