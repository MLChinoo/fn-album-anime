//! 访问密码与登录状态。

use std::sync::Arc;

use axum::extract::{Request, State};
use axum::http::{StatusCode, header};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use serde::Deserialize;
use serde_json::json;

use super::{ApiError, Reply, Shared, bad, conflict};
use crate::app::App;
use crate::{auth, db};

/// 只有这几个接口不需要登录
pub fn public() -> Router<Arc<App>> {
    Router::new()
        .route("/state", get(state))
        .route("/setup", post(setup))
        .route("/login", post(login))
        .route("/logout", post(logout))
}

pub fn private() -> Router<Arc<App>> {
    Router::new().route("/password", post(change_password))
}

async fn logged_in(app: &App, headers: &header::HeaderMap) -> Result<bool, ApiError> {
    let Some(token) = auth::token(headers) else { return Ok(false) };
    Ok(app.db.call(move |c| auth::valid(c, &token)).await?)
}

pub async fn require_login(State(app): Shared, req: Request, next: Next) -> Result<Response, ApiError> {
    if !logged_in(&app, req.headers()).await? {
        return Err(ApiError(StatusCode::UNAUTHORIZED, "请先登录".into()));
    }
    Ok(next.run(req).await)
}

async fn state(State(app): Shared, headers: header::HeaderMap) -> Reply {
    let has_password = app.db.call(|c| Ok(db::get::<String>(c, "password")?.is_some())).await?;
    let logged_in = logged_in(&app, &headers).await?;
    let mut out = json!({"version": app.updater.current, "has_password": has_password, "logged_in": logged_in});
    if logged_in {
        let enabled: i64 = app.db.call(|c| Ok(c.query_row("SELECT count(*) FROM albums WHERE enabled=1 AND gone=0", [], |r| r.get(0))?)).await?;
        out["nas"] = json!(app.nas.status());
        out["enabled_albums"] = enabled.into();
    }
    Ok(Json(out))
}

#[derive(Deserialize)]
struct Password {
    password: String,
    #[serde(default)]
    new_password: String,
}

fn with_cookie(cookie: String) -> Response {
    ([(header::SET_COOKIE, cookie)], Json(json!({"ok": true}))).into_response()
}

async fn blocking<T: Send + 'static>(f: impl FnOnce() -> T + Send + 'static) -> Result<T, ApiError> {
    tokio::task::spawn_blocking(f).await.map_err(|e| ApiError::from(anyhow::Error::from(e)))
}

async fn setup(State(app): Shared, Json(p): Json<Password>) -> Result<Response, ApiError> {
    let hash = blocking(move || auth::hash_password(&p.password)).await?.map_err(bad)?;
    let cookie = app.db.tx(move |c| {
        if db::get::<String>(c, "password")?.is_some() {
            return Ok(None);
        }
        db::set(c, "password", &hash)?;
        auth::start(c).map(Some)
    }).await?;
    cookie.map(with_cookie).ok_or_else(|| conflict("已经设置过访问密码"))
}

/// 核对密码并计入限速
async fn verify(app: &App, password: String) -> Result<(), ApiError> {
    let wait = app.limiter.lock().unwrap().wait(db::now());
    if wait > 0 {
        return Err(ApiError(StatusCode::TOO_MANY_REQUESTS, format!("尝试次数过多，请 {wait} 秒后再试")));
    }
    let hash = app.db.call(|c| db::get::<String>(c, "password")).await?.ok_or_else(|| bad("还没有设置访问密码"))?;
    let good = blocking(move || auth::check_password(&password, &hash)).await?;
    app.limiter.lock().unwrap().record(good, db::now());
    if good { Ok(()) } else { Err(ApiError(StatusCode::FORBIDDEN, "密码不正确".into())) }
}

async fn login(State(app): Shared, Json(p): Json<Password>) -> Result<Response, ApiError> {
    verify(&app, p.password).await?;
    Ok(with_cookie(app.db.tx(|c| auth::start(c)).await?))
}

async fn logout(State(app): Shared, headers: header::HeaderMap) -> Result<Response, ApiError> {
    if let Some(t) = auth::token(&headers) {
        app.db.tx(move |c| auth::end(c, &t)).await?;
    }
    Ok(with_cookie(auth::CLEAR_COOKIE.into()))
}

async fn change_password(State(app): Shared, Json(p): Json<Password>) -> Result<Response, ApiError> {
    verify(&app, p.password).await?;
    let hash = blocking(move || auth::hash_password(&p.new_password)).await?.map_err(bad)?;
    Ok(with_cookie(app.db.tx(move |c| {
        db::set(c, "password", &hash)?;
        c.execute("DELETE FROM logins", [])?; // 其他设备需要重新登录
        auth::start(c)
    }).await?))
}
