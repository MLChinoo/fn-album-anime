//! 图库里的内容：相册列表和照片图片。

use std::sync::Arc;

use axum::body::Body;
use axum::extract::{Path, State};
use axum::http::{HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use axum::{Json, Router};
use rusqlite::{Connection, OptionalExtension};
use serde::Deserialize;
use serde_json::{Value, json};

use super::{ApiError, Reply, Shared, bad, ok};
use crate::app::App;
use crate::settings::Settings;
use crate::suggest::{self, IN_ALBUM};

pub fn routes() -> Router<Arc<App>> {
    Router::new()
        .route("/albums", get(albums).post(set_albums))
        .route("/photos/{id}/{size}", get(photo_image))
}

/// 只画了一个人物的动漫图，看得出是谁
const CLEAR: &str = "ifnull(p.scan='done' AND p.anime>=0.5 AND p.people=1, 0)";

/// 照片里最大的人物，网页用来裁出头像。位置以缩略图的像素计
fn person(c: &Connection, photo: i64) -> anyhow::Result<Option<Value>> {
    let found: Option<(String, f64)> = c.prepare_cached("SELECT bbox, area FROM people WHERE photo_id=? ORDER BY area DESC LIMIT 1")?
        .query_row([photo], |r| Ok((r.get(0)?, r.get(1)?))).optional()?;
    found.map(|(bbox, area)| Ok(json!({"bbox": serde_json::from_str::<Value>(&bbox)?, "area": area}))).transpose()
}

async fn albums(State(app): Shared) -> Reply {
    let list = app.db.call(|c| {
        let s = Settings::load(c)?;
        let mut list = c.prepare(&format!("SELECT a.id, a.name, a.photo_count, a.enabled,
                (SELECT count(*) FROM {IN_ALBUM} WHERE m.album_id=a.id AND p.gone=0 AND {CLEAR}),
                (SELECT m.photo_id FROM {IN_ALBUM} WHERE m.album_id=a.id AND p.gone=0 ORDER BY {CLEAR} DESC, p.taken DESC LIMIT 1)
            FROM albums a WHERE a.gone=0 ORDER BY a.photo_count DESC, a.name"))?
            .query_map([], |r| {
                let (count, refs): (i64, i64) = (r.get(2)?, r.get(4)?);
                Ok(json!({"id": r.get::<_, i64>(0)?, "name": r.get::<_, String>(1)?, "photo_count": count, "enabled": r.get::<_, bool>(3)?,
                    "references": refs.min(s.references.into()), "small": count < s.small_album.into(), "cover": r.get::<_, Option<i64>>(5)?}))
            })?.collect::<Result<Vec<_>, _>>()?;
        for a in &mut list {
            a["person"] = json!(a["cover"].as_i64().map(|id| person(c, id)).transpose()?.flatten());
        }
        Ok(list)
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
    app.refs_changed();
    ok()
}

/// 可用的飞牛连接
pub fn photos(app: &App) -> Result<fnos::Photos, ApiError> {
    app.nas.photos().ok_or_else(|| ApiError(StatusCode::BAD_GATEWAY, "没有连接飞牛".into()))
}

/// 浏览器都能显示的格式
const VIEWABLE: [&str; 5] = ["image/jpeg", "image/png", "image/apng", "image/webp", "image/gif"];
/// 图片内容不会变，浏览器可以留着用一天
const KEEP: &str = "private, max-age=86400";

/// 图片由后端代为读取，浏览器接触不到飞牛的令牌。
async fn photo_image(State(app): Shared, Path((id, size)): Path<(i64, String)>) -> Result<Response, ApiError> {
    let column = match size.as_str() {
        "s" => "s_url",
        "m" | "o" => "m_url",
        _ => return Err(bad("尺寸无效")),
    };
    let url: String = app.db.call(move |c| Ok(c.query_row(&format!("SELECT {column} FROM photos WHERE id=?"), [id], |r| r.get(0)).optional()?)).await?
        .filter(|u: &String| !u.is_empty()).ok_or_else(|| ApiError(StatusCode::NOT_FOUND, "没有这张照片，或飞牛还没有生成缩略图".into()))?;
    let nas = photos(&app)?;
    let _slot = app.image_slots.acquire().await.map_err(anyhow::Error::from)?;
    if size == "o" {
        let r = app.nas.check(nas.original(&fnos::Photo::original_url(&url).ok_or_else(|| bad("没有原图地址"))?).await)?;
        let kind = r.headers().get(header::CONTENT_TYPE).and_then(|v| v.to_str().ok()).unwrap_or_default().to_owned();
        if !VIEWABLE.contains(&kind.as_str()) {
            return Err(ApiError(StatusCode::UNSUPPORTED_MEDIA_TYPE, "浏览器不能显示这种格式的原图".into()));
        }
        let mut out = Body::from_stream(r.bytes_stream()).into_response();
        out.headers_mut().insert(header::CONTENT_TYPE, HeaderValue::from_str(&kind).map_err(anyhow::Error::from)?);
        out.headers_mut().insert(header::CACHE_CONTROL, HeaderValue::from_static(KEEP));
        return Ok(out);
    }
    let (image, kind) = app.nas.check(nas.image(&url).await)?;
    let kind = if VIEWABLE.contains(&kind.as_str()) { kind } else { "application/octet-stream".into() };
    Ok(([(header::CONTENT_TYPE, kind), (header::CACHE_CONTROL, KEEP.into())], image).into_response())
}
