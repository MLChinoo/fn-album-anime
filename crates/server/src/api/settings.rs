//! 设置与应用内更新。

use std::sync::Arc;

use axum::body::Body;
use axum::extract::{DefaultBodyLimit, State};
use axum::http::StatusCode;
use axum::routing::{get, post};
use axum::{Json, Router};
use bundle::Version;
use serde::Deserialize;
use serde_json::json;

use super::{ApiError, Reply, Shared, bad, ok};
use crate::app::App;
use crate::settings::Settings;
use crate::{duplicates, suggest, update};

pub fn routes() -> Router<Arc<App>> {
    Router::new()
        .route("/settings", get(settings).put(save))
        .route("/settings/preview", post(preview))
        .route("/update", get(async |State(app): Shared| Json(update::report(&app))))
        .route("/update/check", post(check))
        .route("/update/install", post(install))
        .route("/update/upload", post(upload).layer(DefaultBodyLimit::disable()))
        .route("/update/rollback", post(rollback))
}

async fn settings(State(app): Shared) -> Reply {
    Ok(Json(json!(app.db.call(|c| Settings::load(c)).await?)))
}

/// 如果改成这样的设置，有多少照片和相似分组要处理。不保存。
async fn preview(State(app): Shared, Json(s): Json<Settings>) -> Reply {
    s.validate().map_err(bad)?;
    let speed = app.status.lock().unwrap().seconds_per_photo;
    let ((unsorted, pending), duplicates) = app.db.call(move |c| Ok((suggest::count_unsorted(c, &s)?, duplicates::overview(c, &s)?))).await?;
    Ok(Json(json!({"unsorted": unsorted, "pending": pending, "seconds_per_photo": speed, "duplicates": duplicates})))
}

async fn save(State(app): Shared, Json(s): Json<Settings>) -> Reply {
    s.validate().map_err(bad)?;
    app.db.tx(move |c| {
        s.save(c)?;
        suggest::derive_all(c, &s)
    }).await?;
    app.refs_changed();
    ok()
}

async fn check(State(app): Shared) -> Reply {
    app.updater.check(&app.db).await.map_err(|e| ApiError(StatusCode::BAD_GATEWAY, format!("{e:#}")))?;
    Ok(Json(update::report(&app)))
}

#[derive(Deserialize)]
struct Install {
    version: Version,
}

/// 在后台下载安装，进度从 GET /update 读取
async fn install(State(app): Shared, Json(f): Json<Install>) -> Reply {
    if app.updater.state.lock().unwrap().installing {
        return Err(bad("正在安装更新"));
    }
    tokio::spawn(async move { update::guarded(&app, update::install_online(&app, f.version)).await });
    ok()
}

async fn upload(State(app): Shared, body: Body) -> Reply {
    update::guarded(&app, update::install_offline(&app, body.into_data_stream())).await.map_err(|e| bad(format!("{e:#}")))?;
    ok()
}

async fn rollback(State(app): Shared) -> Reply {
    update::rollback(&app).await.map_err(|e| bad(format!("{e:#}")))?;
    ok()
}
