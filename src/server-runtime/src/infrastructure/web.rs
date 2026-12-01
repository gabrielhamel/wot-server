use anyhow::{Result, ensure};
use axum::{
    Router,
    body::Bytes,
    extract::Path as RoutePath,
    http::{StatusCode, header},
    response::{IntoResponse, Response},
    routing::{MethodRouter, get, get_service},
};
use std::path::Path;
use tower_http::services::{ServeDir, ServeFile};

mod bundle {
    include!(concat!(env!("OUT_DIR"), "/web-bundle/bundle.rs"));
}

pub(crate) struct WebAssets {
    pub router: Router,
    pub index: MethodRouter,
    pub source: &'static str,
}

pub(crate) fn assets(directory: Option<&Path>) -> Result<WebAssets> {
    let (router, index, source) = if let Some(directory) = directory {
        let index = directory.join("index.html");
        let assets = directory.join("assets");
        ensure!(
            index.is_file() && assets.is_dir(),
            "Build the web UI before using {}",
            directory.display()
        );
        (
            Router::new().nest_service(
                "/assets",
                ServeDir::new(assets).append_index_html_on_directories(false),
            ),
            get_service(ServeFile::new(index)),
            "directory",
        )
    } else {
        (
            Router::new().route("/assets/{*path}", get(embedded_asset)),
            get(embedded_index),
            "bundle",
        )
    };
    Ok(WebAssets {
        router,
        index,
        source,
    })
}

async fn embedded_index() -> impl IntoResponse {
    (
        [(header::CONTENT_TYPE, "text/html; charset=utf-8")],
        Bytes::from_static(bundle::INDEX),
    )
}

async fn embedded_asset(RoutePath(path): RoutePath<String>) -> Response {
    let Some(bytes) = bundle::asset(&format!("assets/{path}")) else {
        return StatusCode::NOT_FOUND.into_response();
    };
    let mime = mime_guess::from_path(path).first_or_octet_stream();
    (
        [(header::CONTENT_TYPE, mime.essence_str())],
        Bytes::from_static(bytes),
    )
        .into_response()
}
