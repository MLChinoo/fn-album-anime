//! 连接飞牛：确认证书、登录、两步验证、断开。

use std::sync::Arc;

use axum::extract::State;
use axum::routing::post;
use axum::{Json, Router};
use fnos::{Endpoint, LoginOutcome};
use serde::Deserialize;
use serde_json::json;

use super::{ApiError, Reply, Shared, bad, ok};
use crate::app::{App, PendingLogin};
use crate::db;

pub fn routes() -> Router<Arc<App>> {
    Router::new()
        .route("/nas/probe", post(probe))
        .route("/nas/login", post(login))
        .route("/nas/verify", post(verify))
        .route("/nas/disconnect", post(disconnect))
}

/// 只保留协议、主机和端口
fn clean_url(url: &str) -> Result<String, ApiError> {
    let url = url.trim();
    let url = if url.contains("://") { url.to_owned() } else { format!("https://{url}") };
    let u = reqwest::Url::parse(&url).map_err(|_| bad("地址格式不对"))?;
    if !["http", "https"].contains(&u.scheme()) || u.host_str().is_none() || !u.username().is_empty() {
        return Err(bad("地址应类似 https://192.168.1.2:5667"));
    }
    Ok(u.origin().ascii_serialization())
}

#[derive(Deserialize)]
struct Form {
    url: String,
    #[serde(default)]
    cert_sha256: Option<String>,
    #[serde(default)]
    user: String,
    #[serde(default)]
    password: String,
}

async fn probe(Json(f): Json<Form>) -> Reply {
    let url = clean_url(&f.url)?;
    let cert = match url.starts_with("https://") {
        true => Some(fnos::fetch_fingerprint(&url).await?),
        false => None,
    };
    Ok(Json(json!({"url": url, "cert_sha256": cert})))
}

async fn login(State(app): Shared, Json(f): Json<Form>) -> Reply {
    let url = clean_url(&f.url)?;
    if url.starts_with("https://") && f.cert_sha256.is_none() {
        return Err(bad("请先确认 NAS 的证书指纹"));
    }
    let endpoint = Endpoint { url, cert_sha256: f.cert_sha256 };
    let device: String = app.db.call(|c| db::get(c, "device_id")).await?.unwrap_or_default();
    // 密码只在这里使用，不保存也不记录
    match fnos::login(&endpoint, &device, &f.user, &f.password).await? {
        LoginOutcome::Done(session) => connected(&app, session).await,
        LoginOutcome::NeedCode { access_token } => {
            *app.pending_login.lock().unwrap() = Some(PendingLogin { endpoint, access_token, at: db::now() });
            Ok(Json(json!({"need_code": true})))
        }
    }
}

#[derive(Deserialize)]
struct Code {
    code: String,
}

async fn verify(State(app): Shared, Json(f): Json<Code>) -> Reply {
    let (endpoint, access_token) = app.pending_login.lock().unwrap().as_ref().filter(|p| db::now() - p.at < 300)
        .map(|p| (p.endpoint.clone(), p.access_token.clone())).ok_or_else(|| bad("登录已超时，请重新输入密码"))?;
    let device: String = app.db.call(|c| db::get(c, "device_id")).await?.unwrap_or_default();
    let session = fnos::verify_code(&endpoint, &device, &access_token, f.code.trim()).await?;
    *app.pending_login.lock().unwrap() = None;
    connected(&app, session).await
}

async fn connected(app: &App, session: fnos::Session) -> Reply {
    app.nas.connect(session)?;
    app.event("info", "已连接飞牛").await;
    app.sync_soon();
    ok()
}

async fn disconnect(State(app): Shared) -> Reply {
    app.nas.disconnect()?;
    ok()
}
