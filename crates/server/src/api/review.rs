//! 审核：分组确认、逐张处理、忽略、删除、撤销。

use std::sync::Arc;

use axum::extract::{Path, Query, State};
use axum::routing::{get, post};
use axum::{Json, Router};
use rusqlite::OptionalExtension;
use serde::Deserialize;
use serde_json::json;

use super::{Ids, Page, Reply, Shared, conflict, library, ok};
use crate::app::App;
use crate::review;

pub fn routes() -> Router<Arc<App>> {
    Router::new()
        .route("/review", get(summary))
        .route("/review/group/{album}", get(group).post(decide_group))
        .route("/review/photos", post(list))
        .route("/review/photos/{id}", post(decide_photo))
        .route("/review/photos/{id}/recycle", post(recycle))
        .route("/review/photos/{id}/restore", post(restore))
        .route("/review/assign", post(assign))
        .route("/review/ignore", post(ignore))
        .route("/review/unignore", post(unignore))
        .route("/review/undo", post(undo))
}

async fn summary(State(app): Shared) -> Reply {
    Ok(Json(app.db.call(|c| review::summary(c)).await?))
}

async fn group(State(app): Shared, Path(album): Path<i64>, Query(p): Query<Page>) -> Reply {
    Ok(Json(json!(app.db.call(move |c| review::group(c, album, p.offset, p.limit.min(500))).await?)))
}

#[derive(Deserialize)]
struct Wanted {
    tier: String,
    #[serde(default)]
    why: String,
    #[serde(default)]
    have: Vec<i64>,
    limit: usize,
}

async fn list(State(app): Shared, Json(f): Json<Wanted>) -> Reply {
    Ok(Json(app.db.call(move |c| review::list(c, &f.tier, &f.why, &f.have, f.limit.min(200))).await?))
}

#[derive(Deserialize)]
struct GroupDecision {
    accept: Vec<i64>,
    #[serde(default)]
    hold: Vec<i64>,
}

async fn decide_group(State(app): Shared, Path(album): Path<i64>, Json(f): Json<GroupDecision>) -> Reply {
    let (batch, accepted, held) = app.db.tx(move |c| review::decide_group(c, album, &f.accept, &f.hold)).await?;
    Ok(Json(json!({"batch": batch, "accepted": accepted, "held": held, "undo_seconds": app.undo_seconds})))
}

#[derive(Deserialize)]
struct PhotoDecision {
    albums: Vec<i64>,
}

async fn decide_photo(State(app): Shared, Path(id): Path<i64>, Json(f): Json<PhotoDecision>) -> Reply {
    let batch = app.db.tx(move |c| review::decide_photo(c, id, &f.albums)).await?
        .ok_or_else(|| conflict("这张照片已处理，或所选相册不存在"))?;
    Ok(Json(json!({"batch": batch, "undo_seconds": app.undo_seconds})))
}

#[derive(Deserialize)]
struct Assignment {
    ids: Vec<i64>,
    #[serde(default)]
    albums: Vec<i64>,
    name: String,
}

async fn assign(State(app): Shared, Json(f): Json<Assignment>) -> Reply {
    let (batch, count, new) = app.db.tx(move |c| review::assign(c, &f.ids, &f.albums, &f.name)).await?.map_err(conflict)?;
    Ok(Json(json!({"batch": batch, "count": count, "new": new, "undo_seconds": app.undo_seconds})))
}

async fn ignore(State(app): Shared, Json(f): Json<Ids>) -> Reply {
    let batch = app.db.tx(move |c| review::ignore(c, &f.ids)).await?;
    Ok(Json(json!({"batch": batch})))
}

async fn unignore(State(app): Shared, Json(f): Json<Ids>) -> Reply {
    let shown = app.db.tx(move |c| review::unignore(c, &f.ids)).await?;
    Ok(Json(json!({"shown": shown})))
}

async fn recycle(State(app): Shared, Path(id): Path<i64>) -> Reply {
    move_to_bin(app, id, true).await
}

async fn restore(State(app): Shared, Path(id): Path<i64>) -> Reply {
    move_to_bin(app, id, false).await
}

/// 放进或移出飞牛的回收站。放在独立任务里，浏览器中途断开也会做完并记录。
async fn move_to_bin(app: Arc<App>, id: i64, recycle: bool) -> Reply {
    tokio::spawn(async move {
        let _busy = app.nas_busy.lock().await; // 与同步互斥，避免同步用旧列表把它放回来
        let nas = library::photos(&app)?;
        let name: Option<String> = app.db.call(move |c| if recycle { review::deletable(c, id) } else {
            Ok(c.query_row("SELECT name FROM photos WHERE id=? AND gone=1", [id], |r| r.get(0)).optional()?)
        }).await?;
        let name = name.ok_or_else(|| conflict(if recycle { "这张照片已处理，或正在加入相册，请稍后再试" } else { "这张照片不在回收站里" }))?;
        app.nas.check(if recycle { nas.recycle(&[id]).await } else { nas.restore(&[id]).await })?;
        app.db.tx(move |c| review::set_gone(c, id, recycle)).await?;
        app.event("info", if recycle { format!("已把 {name} 移到飞牛相册的回收站") } else { format!("已从飞牛相册的回收站还原 {name}") }).await;
        ok()
    }).await.map_err(anyhow::Error::from)?
}

#[derive(Deserialize)]
struct Undo {
    batch: i64,
}

async fn undo(State(app): Shared, Json(f): Json<Undo>) -> Reply {
    let (undone, already_written) = app.db.tx(move |c| review::undo(c, f.batch)).await?;
    Ok(Json(json!({"undone": undone, "already_written": already_written})))
}
