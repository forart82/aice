include!(concat!(env!("OUT_DIR"), "/web_assets.rs"));

use crate::http::HttpResponse;

pub fn serve_static(path: &str) -> Option<HttpResponse> {
    match path {
        "/" | "/index.html" => Some(
            HttpResponse::new(200, "text/html; charset=utf-8", INDEX_HTML.as_bytes().to_vec())
                .with_cache("no-cache"),
        ),
        "/styles.css" => Some(
            HttpResponse::new(200, "text/css; charset=utf-8", STYLES_CSS.as_bytes().to_vec())
                .with_cache("no-cache"),
        ),
        "/app.js" => Some(
            HttpResponse::new(
                200,
                "application/javascript; charset=utf-8",
                APP_JS.as_bytes().to_vec(),
            )
            .with_cache("no-cache"),
        ),
        "/favicon.ico" => Some(
            HttpResponse::new(200, "image/svg+xml", b"<svg xmlns=\"http://www.w3.org/2000/svg\"/>".to_vec())
                .with_cache("public, max-age=86400"),
        ),
        _ => None,
    }
}
