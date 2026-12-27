use axum::{
    http::{StatusCode, Uri, header},
    response::IntoResponse,
};

fn asset(path: &str) -> Option<(&'static str, &'static [u8])> {
    include!(concat!(env!("OUT_DIR"), "/assets.rs"))
}

pub async fn serve(uri: Uri) -> Result<impl IntoResponse, StatusCode> {
    let path = if uri.path() == "/" {
        "/index.html"
    } else {
        uri.path()
    };
    let (mime, bytes) = asset(path).ok_or(StatusCode::NOT_FOUND)?;
    Ok(([(header::CONTENT_TYPE, mime)], bytes))
}

#[test]
fn only_built_assets_are_served() {
    for path in ["/index.html", "/app.js", "/app.css", "/licenses.txt"] {
        assert!(!asset(path).unwrap().1.is_empty());
    }
    assert!(asset("/../Cargo.toml").is_none());
    assert!(asset("/src/App.tsx").is_none());
}
