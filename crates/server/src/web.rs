//! 内嵌的网页文件。除了字体，构建网页时都已压缩成 .gz，直接发送。

use axum::http::{HeaderMap, HeaderValue, StatusCode, Uri, header};
use axum::response::{IntoResponse, Response};
use rust_embed::RustEmbed;

#[derive(RustEmbed)]
#[folder = "../../web/dist"]
#[allow_missing = true] // 没有构建网页时也能编译和测试后端
struct Files;

/// 脚本、样式、图片和字体都只能来自本站的文件，不允许写在网页里的
const POLICY: &str = "default-src 'self'; object-src 'none'; base-uri 'none'; form-action 'self'; frame-ancestors 'none'";

pub async fn page(uri: Uri) -> Response {
    let path = match uri.path().trim_start_matches('/') {
        "" => "index.html",
        p => p,
    };
    let kind = match path.rsplit('.').next() {
        Some("html") => "text/html; charset=utf-8",
        Some("js") => "text/javascript; charset=utf-8",
        Some("css") => "text/css; charset=utf-8",
        Some("txt") => "text/plain; charset=utf-8",
        Some("svg") => "image/svg+xml",
        Some("woff2") => "font/woff2",
        _ => "application/octet-stream",
    };
    let packed = kind != "font/woff2"; // 字体本身就是压缩格式
    let Some(file) = Files::get(&if packed { format!("{path}.gz") } else { path.into() }) else {
        return (StatusCode::NOT_FOUND, "没有这个页面").into_response();
    };
    let mut h = HeaderMap::new();
    h.insert(header::CONTENT_TYPE, HeaderValue::from_static(kind));
    if packed {
        h.insert(header::CONTENT_ENCODING, HeaderValue::from_static("gzip"));
    }
    h.insert(header::CONTENT_SECURITY_POLICY, HeaderValue::from_static(POLICY));
    // assets 里的文件名带内容哈希，可以一直缓存；首页每次都取新的，更新后立即生效
    h.insert(header::CACHE_CONTROL, HeaderValue::from_static(if path.starts_with("assets/") { "public, max-age=31536000, immutable" } else { "no-cache" }));
    (h, file.data).into_response()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 没有构建网页时没有文件可查；发布前的测试一定会先构建
    #[tokio::test]
    async fn every_file_can_be_opened() {
        for name in Files::iter() {
            let path = name.trim_end_matches(".gz");
            let r = page(format!("/{path}").parse().unwrap()).await;
            let get = |h| r.headers().get(h).map(|v| v.to_str().unwrap());
            assert_eq!(r.status(), StatusCode::OK, "{path}");
            assert_ne!(get(header::CONTENT_TYPE), Some("application/octet-stream"), "{path}");
            assert_eq!(get(header::CONTENT_ENCODING), (!path.ends_with(".woff2")).then_some("gzip"), "{path}");
        }
        assert_eq!(page("/assets/none.js".parse().unwrap()).await.status(), StatusCode::NOT_FOUND);
    }
}
