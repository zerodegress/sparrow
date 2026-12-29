//! Embedded Web UI static file server (`rust-embed`).

use axum::http::{StatusCode, Uri, header};
use axum::response::{IntoResponse, Response};
use rust_embed::RustEmbed;

#[derive(RustEmbed)]
#[folder = "../../web/dist"]
struct Assets;

fn content_type_for(path: &str) -> &'static str {
    let lower = path.to_ascii_lowercase();
    if lower.ends_with(".html") {
        "text/html; charset=utf-8"
    } else if lower.ends_with(".js") || lower.ends_with(".mjs") {
        "application/javascript; charset=utf-8"
    } else if lower.ends_with(".css") {
        "text/css; charset=utf-8"
    } else if lower.ends_with(".json") {
        "application/json; charset=utf-8"
    } else if lower.ends_with(".svg") {
        "image/svg+xml"
    } else if lower.ends_with(".png") {
        "image/png"
    } else if lower.ends_with(".jpg") || lower.ends_with(".jpeg") {
        "image/jpeg"
    } else if lower.ends_with(".webp") {
        "image/webp"
    } else if lower.ends_with(".ico") {
        "image/x-icon"
    } else if lower.ends_with(".woff2") {
        "font/woff2"
    } else if lower.ends_with(".woff") {
        "font/woff"
    } else if lower.ends_with(".txt") {
        "text/plain; charset=utf-8"
    } else {
        "application/octet-stream"
    }
}

pub async fn static_handler(uri: Uri) -> Response {
    let raw_path = uri.path();
    // Never mask unmatched API or gateway routes with index.html.
    if raw_path.starts_with("/api/")
        || raw_path == "/api"
        || raw_path.starts_with("/v1/")
        || raw_path.starts_with("/v1beta/")
    {
        return (StatusCode::NOT_FOUND, "not found").into_response();
    }

    let trimmed = raw_path.trim_start_matches('/');
    let req_path = if trimmed.is_empty() { "index.html" } else { trimmed };

    let (resolved, file) = match Assets::get(req_path) {
        Some(f) => (req_path, f),
        None => {
            // SPA fallback only for extension-less routes.
            let last_seg = req_path.rsplit('/').next().unwrap_or(req_path);
            if last_seg.contains('.') {
                return (StatusCode::NOT_FOUND, "not found").into_response();
            }
            match Assets::get("index.html") {
                Some(f) => ("index.html", f),
                None => {
                    return (
                        StatusCode::OK,
                        [(header::CONTENT_TYPE, "text/html; charset=utf-8")],
                        "<!doctype html><html><body style='font-family:sans-serif;background:#111;color:#eee;padding:2rem'><h1>Sparrow</h1><p>Web UI assets are not built yet. Run <code>mise run web-build</code> and rebuild.</p></body></html>",
                    )
                        .into_response();
                }
            }
        }
    };

    let cache = if resolved.starts_with("assets/") {
        "public, max-age=31536000, immutable"
    } else {
        "no-cache"
    };
    (
        StatusCode::OK,
        [
            (header::CONTENT_TYPE, content_type_for(resolved)),
            (header::CACHE_CONTROL, cache),
        ],
        file.data.into_owned(),
    )
        .into_response()
}
