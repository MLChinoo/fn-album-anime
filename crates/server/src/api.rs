//! 网页接口。除健康检查、初始设置和登录外，全部需要先登录。

use std::sync::Arc;
use std::sync::atomic::Ordering::Relaxed;
use std::time::Duration;

use axum::body::Body;
use axum::extract::{DefaultBodyLimit, Path, Query, Request, State};
use axum::http::{HeaderValue, StatusCode, header};
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use bundle::Version;
use fnos::{Endpoint, Error as NasError, LoginOutcome};
use rusqlite::OptionalExtension;
use serde::Deserialize;
use serde_json::{Value, json};

use crate::app::{App, PendingLogin};
use crate::settings::Settings;
use crate::{auth, db, duplicates, review, suggest, update, web, writer};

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

fn bad(message: impl std::fmt::Display) -> ApiError {
    ApiError(StatusCode::BAD_REQUEST, message.to_string())
}

fn ok() -> Reply {
    Ok(Json(json!({"ok": true})))
}

pub fn router(app: Arc<App>) -> Router {
    let private = Router::new()
        .route("/password", post(change_password))
        .route("/nas/probe", post(nas_probe))
        .route("/nas/login", post(nas_login))
        .route("/nas/verify", post(nas_verify))
        .route("/nas/disconnect", post(nas_disconnect))
        .route("/albums", get(albums).post(set_albums))
        .route("/review", get(review_summary))
        .route("/review/group/{album}", get(review_group).post(decide_group))
        .route("/review/photos", get(review_list))
        .route("/review/photos/{id}", post(decide_photo))
        .route("/review/photos/{id}/recycle", post(recycle))
        .route("/review/photos/{id}/restore", post(restore))
        .route("/review/assign", post(assign))
        .route("/review/ignore", post(ignore))
        .route("/review/unignore", post(unignore))
        .route("/review/undo", post(undo))
        .route("/duplicates", get(duplicates_summary))
        .route("/duplicates/groups", get(duplicate_groups))
        .route("/duplicates/start", post(find_duplicates))
        .route("/duplicates/resolve", post(resolve_duplicates))
        .route("/duplicates/dismiss", post(dismiss_duplicates))
        .route("/photos/{id}/{size}", get(photo_image))
        .route("/tasks", get(tasks))
        .route("/tasks/scan", post(scan_now))
        .route("/tasks/pause", post(pause))
        .route("/tasks/retry", post(retry_failed))
        .route("/writes", get(writes))
        .route("/writes/resume", post(resume_writes))
        .route("/events", get(events))
        .route("/settings", get(settings).put(save_settings))
        .route("/settings/preview", post(preview_settings))
        .route("/update", get(async |State(app): Shared| Json(update::report(&app))))
        .route("/update/check", post(update_check))
        .route("/update/install", post(update_install))
        .route("/update/upload", post(update_upload).layer(DefaultBodyLimit::disable()))
        .route("/update/rollback", post(update_rollback))
        .route_layer(middleware::from_fn_with_state(app.clone(), require_login));
    let api = Router::new()
        .route("/state", get(state))
        .route("/setup", post(setup))
        .route("/login", post(login))
        .route("/logout", post(logout))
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

async fn logged_in(app: &App, headers: &header::HeaderMap) -> Result<bool, ApiError> {
    let Some(token) = auth::token(headers) else { return Ok(false) };
    Ok(app.db.call(move |c| auth::valid(c, &token)).await?)
}

async fn require_login(State(app): Shared, req: Request, next: Next) -> Result<Response, ApiError> {
    if !logged_in(&app, req.headers()).await? {
        return Err(ApiError(StatusCode::UNAUTHORIZED, "请先登录".into()));
    }
    Ok(next.run(req).await)
}

// ---- 访问密码 ----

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
    cookie.map(with_cookie).ok_or_else(|| ApiError(StatusCode::CONFLICT, "已经设置过访问密码".into()))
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

// ---- 飞牛连接 ----

fn nas_error(app: &App, e: NasError) -> ApiError {
    if matches!(e, NasError::Unauthorized) {
        app.nas.set_expired();
    }
    ApiError(if matches!(e, NasError::Login(_)) { StatusCode::BAD_REQUEST } else { StatusCode::BAD_GATEWAY }, e.to_string())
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
struct NasForm {
    url: String,
    #[serde(default)]
    cert_sha256: Option<String>,
    #[serde(default)]
    user: String,
    #[serde(default)]
    password: String,
}

async fn nas_probe(State(app): Shared, Json(f): Json<NasForm>) -> Reply {
    let url = clean_url(&f.url)?;
    let cert = match url.starts_with("https://") {
        true => Some(fnos::fetch_fingerprint(&url).await.map_err(|e| nas_error(&app, e))?),
        false => None,
    };
    Ok(Json(json!({"url": url, "cert_sha256": cert})))
}

async fn nas_login(State(app): Shared, Json(f): Json<NasForm>) -> Reply {
    let url = clean_url(&f.url)?;
    if url.starts_with("https://") && f.cert_sha256.is_none() {
        return Err(bad("请先确认 NAS 的证书指纹"));
    }
    let endpoint = Endpoint { url, cert_sha256: f.cert_sha256 };
    let device: String = app.db.call(|c| db::get(c, "device_id")).await?.unwrap_or_default();
    // 密码只在这里使用，不保存也不记录
    match fnos::login(&endpoint, &device, &f.user, &f.password).await.map_err(|e| nas_error(&app, e))? {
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

async fn nas_verify(State(app): Shared, Json(f): Json<Code>) -> Reply {
    let (endpoint, access_token) = app.pending_login.lock().unwrap().as_ref().filter(|p| db::now() - p.at < 300)
        .map(|p| (p.endpoint.clone(), p.access_token.clone())).ok_or_else(|| bad("登录已超时，请重新输入密码"))?;
    let device: String = app.db.call(|c| db::get(c, "device_id")).await?.unwrap_or_default();
    let session = fnos::verify_code(&endpoint, &device, &access_token, f.code.trim()).await.map_err(|e| nas_error(&app, e))?;
    *app.pending_login.lock().unwrap() = None;
    connected(&app, session).await
}

async fn connected(app: &App, session: fnos::Session) -> Reply {
    app.nas.connect(session)?;
    app.event("info", "已连接飞牛").await;
    app.sync_now.store(true, Relaxed);
    app.wake.notify_one();
    ok()
}

async fn nas_disconnect(State(app): Shared) -> Reply {
    app.nas.disconnect()?;
    ok()
}

// ---- 相册 ----

async fn albums(State(app): Shared) -> Reply {
    let list = app.db.call(|c| {
        let s = Settings::load(c)?;
        Ok(c.prepare("SELECT a.id, a.name, a.photo_count, a.enabled, (SELECT count(*) FROM members m JOIN photos p ON p.id=m.photo_id
                WHERE m.album_id=a.id AND p.gone=0 AND p.scan='done' AND p.anime>=0.5 AND p.people=1),
                (SELECT m.photo_id FROM members m JOIN photos p ON p.id=m.photo_id WHERE m.album_id=a.id AND p.gone=0 ORDER BY p.taken DESC LIMIT 1)
            FROM albums a WHERE a.gone=0 ORDER BY a.photo_count DESC, a.name")?
            .query_map([], |r| {
                let (count, refs): (i64, i64) = (r.get(2)?, r.get(4)?);
                Ok(json!({"id": r.get::<_, i64>(0)?, "name": r.get::<_, String>(1)?, "photo_count": count, "enabled": r.get::<_, bool>(3)?,
                    "references": refs.min(s.references.into()), "small": count < s.small_album.into(), "cover": r.get::<_, Option<i64>>(5)?}))
            })?.collect::<Result<Vec<_>, _>>()?)
    }).await?;
    Ok(Json(json!(list)))
}

#[derive(Deserialize)]
struct AlbumChoice {
    ids: Vec<i64>,
    enabled: bool,
}

async fn set_albums(State(app): Shared, Json(f): Json<AlbumChoice>) -> Reply {
    app.db.tx(move |c| {
        for id in &f.ids {
            c.execute("UPDATE albums SET enabled=? WHERE id=?", (f.enabled, id))?;
        }
        suggest::derive_all(c, &Settings::load(c)?)
    }).await?;
    app.refs_dirty.store(true, Relaxed);
    app.wake.notify_one();
    ok()
}

// ---- 审核 ----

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

async fn review_summary(State(app): Shared) -> Reply {
    Ok(Json(app.db.call(|c| review::summary(c)).await?))
}

async fn review_group(State(app): Shared, Path(album): Path<i64>, Query(p): Query<Page>) -> Reply {
    Ok(Json(json!(app.db.call(move |c| review::group(c, album, p.offset, p.limit.min(500))).await?)))
}

async fn review_list(State(app): Shared, Query(p): Query<Page>) -> Reply {
    Ok(Json(json!(app.db.call(move |c| review::list(c, &p.tier, &p.why, p.offset, p.limit.min(200))).await?)))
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
        .ok_or_else(|| ApiError(StatusCode::CONFLICT, "这张照片已处理，或所选相册不存在".into()))?;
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
    let (batch, count, new) = app.db.tx(move |c| review::assign(c, &f.ids, &f.albums, &f.name)).await?.map_err(|e| ApiError(StatusCode::CONFLICT, e.into()))?;
    Ok(Json(json!({"batch": batch, "count": count, "new": new, "undo_seconds": app.undo_seconds})))
}

#[derive(Deserialize)]
struct Ids {
    ids: Vec<i64>,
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
        let nas = app.nas.photos().ok_or_else(|| ApiError(StatusCode::BAD_GATEWAY, "没有连接飞牛".into()))?;
        let name: Option<String> = app.db.call(move |c| if recycle { review::deletable(c, id) } else {
            Ok(c.query_row("SELECT name FROM photos WHERE id=? AND gone=1", [id], |r| r.get(0)).optional()?)
        }).await?;
        let name = name.ok_or_else(|| ApiError(StatusCode::CONFLICT, if recycle { "这张照片已处理，或正在加入相册，请稍后再试" } else { "这张照片不在回收站里" }.into()))?;
        if recycle { nas.recycle(&[id]).await } else { nas.restore(&[id]).await }.map_err(|e| nas_error(&app, e))?;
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

// ---- 查重 ----

async fn duplicates_summary(State(app): Shared) -> Reply {
    let status = app.status.lock().unwrap().clone();
    let mut out = app.db.call(|c| duplicates::summary(c)).await?;
    out["phase"] = status.phase.into();
    out["error"] = status.error.into();
    Ok(Json(out))
}

async fn duplicate_groups(State(app): Shared, Query(p): Query<Page>) -> Reply {
    Ok(Json(json!(app.db.call(move |c| duplicates::list(c, &p.tier, p.offset as usize, p.limit.min(100) as usize)).await?)))
}

async fn find_duplicates(State(app): Shared) -> Reply {
    app.db.tx(|c| Settings { find_duplicates: true, ..Settings::load(c)? }.save(c)).await?;
    app.force.store(true, Relaxed);
    app.wake.notify_one();
    ok()
}

#[derive(Deserialize)]
struct Choices {
    groups: Vec<duplicates::Choice>,
}

async fn resolve_duplicates(State(app): Shared, Json(f): Json<Choices>) -> Reply {
    if !(1..=100).contains(&f.groups.len()) {
        return Err(bad("选择无效"));
    }
    let (batch, removing) = app.db.tx(move |c| duplicates::resolve(c, &f.groups)).await?.map_err(|e| ApiError(StatusCode::CONFLICT, e.into()))?;
    Ok(Json(json!({"batch": batch, "removing": removing, "undo_seconds": app.undo_seconds})))
}

async fn dismiss_duplicates(State(app): Shared, Json(f): Json<Ids>) -> Reply {
    let batch = app.db.tx(move |c| duplicates::dismiss(c, &f.ids)).await?;
    Ok(Json(json!({"batch": batch, "undo_seconds": app.undo_seconds})))
}

/// 浏览器都能显示的格式
const VIEWABLE: [&str; 5] = ["image/jpeg", "image/png", "image/apng", "image/webp", "image/gif"];

/// 图片由后端代为读取，浏览器接触不到飞牛的令牌。
async fn photo_image(State(app): Shared, Path((id, size)): Path<(i64, String)>) -> Result<Response, ApiError> {
    let column = match size.as_str() {
        "s" => "s_url",
        "m" | "o" => "m_url",
        _ => return Err(bad("尺寸无效")),
    };
    let url: String = app.db.call(move |c| Ok(c.query_row(&format!("SELECT {column} FROM photos WHERE id=?"), [id], |r| r.get(0)).optional()?)).await?
        .filter(|u: &String| !u.is_empty()).ok_or_else(|| ApiError(StatusCode::NOT_FOUND, "没有这张照片，或飞牛还没有生成缩略图".into()))?;
    let nas = app.nas.photos().ok_or_else(|| ApiError(StatusCode::BAD_GATEWAY, "没有连接飞牛".into()))?;
    let _slot = app.image_slots.acquire().await.map_err(anyhow::Error::from)?;
    if size == "o" {
        let r = nas.original(&fnos::Photo::original_url(&url).ok_or_else(|| bad("没有原图地址"))?).await.map_err(|e| nas_error(&app, e))?;
        let kind = r.headers().get(header::CONTENT_TYPE).and_then(|v| v.to_str().ok()).unwrap_or_default().to_owned();
        if !VIEWABLE.contains(&kind.as_str()) {
            return Err(ApiError(StatusCode::UNSUPPORTED_MEDIA_TYPE, "浏览器不能显示这种格式的原图".into()));
        }
        let mut out = Body::from_stream(r.bytes_stream()).into_response();
        out.headers_mut().insert(header::CONTENT_TYPE, HeaderValue::from_str(&kind).map_err(anyhow::Error::from)?);
        out.headers_mut().insert(header::CACHE_CONTROL, HeaderValue::from_static("private, max-age=86400"));
        return Ok(out);
    }
    let (image, kind) = nas.image(&url).await.map_err(|e| nas_error(&app, e))?;
    let kind = if VIEWABLE.contains(&kind.as_str()) { kind } else { "application/octet-stream".into() };
    Ok(([(header::CONTENT_TYPE, kind), (header::CACHE_CONTROL, "private, max-age=86400".into())], image).into_response())
}

// ---- 任务、写入、记录 ----

async fn tasks(State(app): Shared) -> Reply {
    let status = app.status.lock().unwrap().clone();
    let mut out = app.db.call(|c| {
        let s = Settings::load(c)?;
        let one = |sql: String| c.query_row(&sql, [], |r| r.get::<_, i64>(0));
        let (unsorted, pending) = suggest::count_unsorted(c, &s)?;
        Ok(json!({
            "paused": s.paused,
            "last_sync": db::get::<i64>(c, "last_sync")?,
            "unsorted": unsorted,
            "pending": pending,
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
    out["phase"] = status.phase.into();
    out["error"] = status.error.into();
    out["seconds_per_photo"] = status.seconds_per_photo.into();
    Ok(Json(out))
}

async fn scan_now(State(app): Shared) -> Reply {
    app.sync_now.store(true, Relaxed);
    app.force.store(true, Relaxed);
    app.wake.notify_one();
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

async fn settings(State(app): Shared) -> Reply {
    Ok(Json(json!(app.db.call(|c| Settings::load(c)).await?)))
}

/// 如果改成这样的设置，有多少照片要处理。不保存。
async fn preview_settings(State(app): Shared, Json(s): Json<Settings>) -> Reply {
    s.validate().map_err(bad)?;
    let speed = app.status.lock().unwrap().seconds_per_photo;
    let (unsorted, pending) = app.db.call(move |c| suggest::count_unsorted(c, &s)).await?;
    Ok(Json(json!({"unsorted": unsorted, "pending": pending, "seconds_per_photo": speed})))
}

async fn save_settings(State(app): Shared, Json(s): Json<Settings>) -> Reply {
    s.validate().map_err(bad)?;
    app.db.tx(move |c| {
        s.save(c)?;
        suggest::derive_all(c, &s)
    }).await?;
    app.refs_dirty.store(true, Relaxed);
    app.wake.notify_one();
    ok()
}

// ---- 更新 ----

async fn update_check(State(app): Shared) -> Reply {
    app.updater.check(&app.db).await.map_err(|e| ApiError(StatusCode::BAD_GATEWAY, format!("{e:#}")))?;
    Ok(Json(update::report(&app)))
}

#[derive(Deserialize)]
struct Install {
    version: Version,
}

/// 在后台下载安装，进度从 GET /update 读取
async fn update_install(State(app): Shared, Json(f): Json<Install>) -> Reply {
    if app.updater.state.lock().unwrap().installing {
        return Err(bad("正在安装更新"));
    }
    tokio::spawn(async move { update::guarded(&app, update::install_online(&app, f.version)).await });
    ok()
}

async fn update_upload(State(app): Shared, body: Body) -> Reply {
    update::guarded(&app, update::install_offline(&app, body.into_data_stream())).await.map_err(|e| bad(format!("{e:#}")))?;
    ok()
}

async fn update_rollback(State(app): Shared) -> Reply {
    update::rollback(&app).await.map_err(|e| bad(format!("{e:#}")))?;
    ok()
}

/// 等待退出信号；给正在返回的响应留一点时间
pub async fn exiting(app: Arc<App>) {
    let mut rx = app.exit.subscribe();
    let _ = rx.wait_for(|v| v.is_some()).await;
    tokio::time::sleep(Duration::from_millis(300)).await;
}
