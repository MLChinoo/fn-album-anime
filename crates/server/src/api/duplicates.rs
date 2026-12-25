//! 查重：分组列表与用户的选择。

use std::sync::Arc;
use std::sync::atomic::Ordering::Relaxed;

use axum::extract::State;
use axum::routing::{get, post};
use axum::{Json, Router};
use serde::Deserialize;
use serde_json::json;

use super::{Ids, Reply, Shared, bad, conflict, ok};
use crate::app::App;
use crate::duplicates;
use crate::settings::Settings;

pub fn routes() -> Router<Arc<App>> {
    Router::new()
        .route("/duplicates", get(summary))
        .route("/duplicates/groups", post(groups))
        .route("/duplicates/start", post(start))
        .route("/duplicates/resolve", post(resolve))
        .route("/duplicates/dismiss", post(dismiss))
}

async fn summary(State(app): Shared) -> Reply {
    let status = app.status.lock().unwrap().clone();
    let mut out = app.db.call(|c| duplicates::summary(c)).await?;
    out["phase"] = status.phase.into();
    out["error"] = status.error.into();
    Ok(Json(out))
}

#[derive(Deserialize)]
struct Wanted {
    tier: String,
    #[serde(default)]
    have: Vec<Vec<i64>>,
    limit: usize,
}

async fn groups(State(app): Shared, Json(f): Json<Wanted>) -> Reply {
    Ok(Json(app.db.call(move |c| duplicates::list(c, &f.tier, &f.have, f.limit.min(100))).await?))
}

async fn start(State(app): Shared) -> Reply {
    app.db.tx(|c| Settings { find_duplicates: true, ..Settings::load(c)? }.save(c)).await?;
    app.force.store(true, Relaxed);
    app.wake.notify_one();
    ok()
}

#[derive(Deserialize)]
struct Choices {
    groups: Vec<duplicates::Choice>,
}

async fn resolve(State(app): Shared, Json(f): Json<Choices>) -> Reply {
    if !(1..=100).contains(&f.groups.len()) {
        return Err(bad("选择无效"));
    }
    let (batch, removing) = app.db.tx(move |c| duplicates::resolve(c, &f.groups)).await?.map_err(conflict)?;
    Ok(Json(json!({"batch": batch, "removing": removing, "undo_seconds": app.undo_seconds})))
}

async fn dismiss(State(app): Shared, Json(f): Json<Ids>) -> Reply {
    let batch = app.db.tx(move |c| duplicates::dismiss(c, &f.ids)).await?;
    Ok(Json(json!({"batch": batch, "undo_seconds": app.undo_seconds})))
}
