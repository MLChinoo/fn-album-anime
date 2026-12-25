//! 后台任务的进度与控制、写入记录、运行日志。

use std::sync::Arc;
use std::sync::atomic::Ordering::Relaxed;

use axum::extract::{Query, State};
use axum::routing::{get, post};
use axum::{Json, Router};
use serde::Deserialize;
use serde_json::{Value, json};

use super::{Page, Reply, Shared, ok};
use crate::app::App;
use crate::settings::Settings;
use crate::{db, duplicates, suggest, writer};

pub fn routes() -> Router<Arc<App>> {
    Router::new()
        .route("/tasks", get(tasks))
        .route("/tasks/scan", post(scan_now))
        .route("/tasks/pause", post(pause))
        .route("/tasks/retry", post(retry_failed))
        .route("/writes", get(writes))
        .route("/writes/resume", post(resume_writes))
        .route("/events", get(events))
}

async fn tasks(State(app): Shared) -> Reply {
    let status = app.status.lock().unwrap().clone();
    let mut out = app.db.call(|c| {
        let s = Settings::load(c)?;
        let one = |sql: String| c.query_row(&sql, [], |r| r.get::<_, i64>(0));
        let last_scan = db::get::<i64>(c, "last_sync")?;
        let photos = suggest::progress(c, &s)?;
        Ok(json!({
            "paused": s.paused,
            "last_scan": last_scan,
            // 到时间后最多过一分钟才开始
            "next_scan": last_scan.map(|t| s.next_scan(t).max(db::now())),
            "photos": photos,
            // 更新时还开着的 0.3.2 网页要用，它会在 15 秒内自己换成新网页。下个版本可以删掉
            "unsorted": photos.recognised + photos.pending,
            "pending": photos.pending,
            "since": s.since,
            "until": s.until,
            "references_pending": suggest::reference_work(c, &s)?.len(),
            "failed": one("SELECT count(*) FROM photos WHERE scan='failed' AND gone=0".into())?,
            "writes_queued": one("SELECT count(*) FROM writes WHERE state IN ('queued','writing')".into())?,
            "writes_failed": one("SELECT count(*) FROM writes WHERE state='failed'".into())?,
            "writes_stopped": writer::stopped(c)?,
            "removing": one("SELECT count(*) FROM removals WHERE state IN ('queued','working')".into())?,
            "duplicates": if s.find_duplicates { duplicates::progress(c, &s)? } else { Value::Null },
        }))
    }).await?;
    if app.nas.photos().is_none() {
        out["next_scan"] = Value::Null;
    }
    out["phase"] = status.phase.into();
    out["error"] = status.error.into();
    out["seconds_per_photo"] = status.seconds_per_photo.into();
    Ok(Json(out))
}

/// 扫描图库，接着识别新照片。识别暂停时只扫描
async fn scan_now(State(app): Shared) -> Reply {
    if !app.db.call(|c| Ok(Settings::load(c)?.paused)).await? {
        app.force.store(true, Relaxed);
    }
    app.sync_soon();
    ok()
}

#[derive(Deserialize)]
struct Pause {
    paused: bool,
}

async fn pause(State(app): Shared, Json(f): Json<Pause>) -> Reply {
    app.db.tx(move |c| Settings { paused: f.paused, ..Settings::load(c)? }.save(c)).await?;
    app.wake.notify_one();
    ok()
}

async fn retry_failed(State(app): Shared) -> Reply {
    app.db.tx(|c| Ok(c.execute("UPDATE photos SET scan='pending', attempts=0 WHERE scan='failed'", [])?)).await?;
    app.wake.notify_one();
    ok()
}

async fn writes(State(app): Shared, Query(p): Query<Page>) -> Reply {
    let list = app.db.call(move |c| Ok(c.prepare("SELECT w.id, w.photo_id, a.name, w.state, w.error, w.updated_at, w.batch FROM writes w
            LEFT JOIN albums a ON a.id=w.album_id ORDER BY w.updated_at DESC, w.id DESC LIMIT ? OFFSET ?")?
        .query_map((p.limit.min(500), p.offset), |r| Ok(json!({
            "id": r.get::<_, i64>(0)?, "photo_id": r.get::<_, i64>(1)?, "album": r.get::<_, Option<String>>(2)?, "state": r.get::<_, String>(3)?,
            "error": r.get::<_, Option<String>>(4)?, "at": r.get::<_, i64>(5)?, "batch": r.get::<_, i64>(6)?,
        })))?.collect::<Result<Vec<_>, _>>()?)).await?;
    Ok(Json(json!(list)))
}

async fn resume_writes(State(app): Shared) -> Reply {
    app.db.tx(|c| writer::resume(c)).await?;
    ok()
}

async fn events(State(app): Shared, Query(p): Query<Page>) -> Reply {
    let list = app.db.call(move |c| Ok(c.prepare("SELECT at, level, message FROM events ORDER BY id DESC LIMIT ? OFFSET ?")?
        .query_map((p.limit.min(500), p.offset), |r| Ok(json!({"at": r.get::<_, i64>(0)?, "level": r.get::<_, String>(1)?, "message": r.get::<_, String>(2)?})))?
        .collect::<Result<Vec<_>, _>>()?)).await?;
    Ok(Json(json!(list)))
}
