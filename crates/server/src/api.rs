//! 网页接口。除健康检查、初始设置和登录外，全部需要先登录。

mod account;
mod duplicates;
mod library;
mod nas;
mod review;
mod settings;
mod tasks;

use std::sync::Arc;
use std::time::Duration;

use axum::extract::{Request, State};
use axum::http::{HeaderValue, StatusCode, header};
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use axum::{Json, Router};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::app::App;
use crate::{auth, web};

type Shared = State<Arc<App>>;
type Reply = Result<Json<Value>, ApiError>;

pub struct ApiError(StatusCode, String);

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        (self.0, Json(json!({"error": self.1}))).into_response()
    }
}

impl From<anyhow::Error> for ApiError {
    fn from(e: anyhow::Error) -> Self {
        println!("[error] {e:#}");
        Self(StatusCode::INTERNAL_SERVER_ERROR, format!("{e:#}"))
    }
}

impl From<fnos::Error> for ApiError {
    fn from(e: fnos::Error) -> Self {
        Self(if matches!(e, fnos::Error::Login(_)) { StatusCode::BAD_REQUEST } else { StatusCode::BAD_GATEWAY }, e.to_string())
    }
}

fn bad(message: impl std::fmt::Display) -> ApiError {
    ApiError(StatusCode::BAD_REQUEST, message.to_string())
}

/// 请求本身没错，但照片或相册的状态已经变了
fn conflict(message: &str) -> ApiError {
    ApiError(StatusCode::CONFLICT, message.into())
}

fn ok() -> Reply {
    Ok(Json(json!({"ok": true})))
}

/// 列表的筛选和分页
#[derive(Deserialize)]
struct Page {
    #[serde(default)]
    tier: String,
    #[serde(default)]
    why: String,
    #[serde(default)]
    offset: u32,
    #[serde(default = "page_size")]
    limit: u32,
}

fn page_size() -> u32 {
    60
}

#[derive(Deserialize)]
struct Ids {
    ids: Vec<i64>,
}

pub fn router(app: Arc<App>) -> Router {
    let private = Router::new()
        .merge(account::private())
        .merge(nas::routes())
        .merge(library::routes())
        .merge(review::routes())
        .merge(duplicates::routes())
        .merge(tasks::routes())
        .merge(settings::routes())
        .route_layer(middleware::from_fn_with_state(app.clone(), account::require_login));
    let api = Router::new()
        .merge(account::public())
        .merge(private)
        .fallback(async || ApiError(StatusCode::NOT_FOUND, "没有这个接口".into()));
    Router::new()
        .route("/healthz", get(async |State(app): Shared| Json(json!({"version": app.updater.current}))))
        .nest("/api", api)
        .fallback_service(get(web::page))
        .layer(middleware::from_fn(protect))
        .with_state(app)
}

async fn protect(req: Request, next: Next) -> Response {
    if !auth::same_origin(req.method(), req.headers()) {
        return ApiError(StatusCode::FORBIDDEN, "来源不符，拒绝请求".into()).into_response();
    }
    let mut r = next.run(req).await;
    let h = r.headers_mut();
    h.insert(header::X_CONTENT_TYPE_OPTIONS, HeaderValue::from_static("nosniff"));
    h.insert(header::X_FRAME_OPTIONS, HeaderValue::from_static("DENY"));
    h.insert(header::REFERRER_POLICY, HeaderValue::from_static("same-origin"));
    h.entry(header::CACHE_CONTROL).or_insert(HeaderValue::from_static("no-store"));
    r
}

/// 等待退出信号；给正在返回的响应留一点时间
pub async fn exiting(app: Arc<App>) {
    let mut rx = app.exit.subscribe();
    let _ = rx.wait_for(|v| v.is_some()).await;
    tokio::time::sleep(Duration::from_millis(300)).await;
}
