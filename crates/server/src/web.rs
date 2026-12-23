//! 内嵌的网页文件。文本文件在构建网页时已压缩成 .gz，直接发送。

use axum::http::{HeaderMap, HeaderValue, StatusCode, Uri, header};
use axum::response::{IntoResponse, Response};
use rust_embed::RustEmbed;

#[derive(RustEmbed)]
#[folder = "../../web/dist"]
#[allow_missing = true] // 没有构建网页时也能编译和测试后端
struct Files;

/// 组件库会在运行时插入样式，所以样式允许内联；脚本只允许来自本站
const POLICY: &str = "default-src 'self'; style-src 'self' 'unsafe-inline'; img-src 'self' data:; object-src 'none'; base-uri 'none'; form-action 'self'; frame-ancestors 'none'";

pub async fn page(uri: Uri) -> Response {
    let path = match uri.path().trim_start_matches('/') {
        "" => "index.html",
        p => p,
    };
    let Some(file) = Files::get(&format!("{path}.gz")) else {
        return (StatusCode::NOT_FOUND, "没有这个页面").into_response();
    };
    let kind = match path.rsplit('.').next() {
        Some("html") => "text/html; charset=utf-8",
        Some("js") => "text/javascript; charset=utf-8",
        Some("css") => "text/css; charset=utf-8",
        Some("svg") => "image/svg+xml",
        _ => "application/octet-stream",
    };
    let mut h = HeaderMap::new();
    h.insert(header::CONTENT_TYPE, HeaderValue::from_static(kind));
    h.insert(header::CONTENT_ENCODING, HeaderValue::from_static("gzip"));
    h.insert(header::CONTENT_SECURITY_POLICY, HeaderValue::from_static(POLICY));
    // assets 里的文件名带内容哈希，可以一直缓存；首页每次都取新的，更新后立即生效
    h.insert(header::CACHE_CONTROL, HeaderValue::from_static(if path.starts_with("assets/") { "public, max-age=31536000, immutable" } else { "no-cache" }));
    (h, file.data).into_response()
}
