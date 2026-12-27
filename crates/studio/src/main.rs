//! Local, single-user session console. Assets ship inside the executable.
#![forbid(unsafe_code)]
mod api;
mod assets;
mod demo;
mod sessions;
mod stream;
use anyhow::{Context, Result, ensure};
use axum::{
    Router,
    extract::{DefaultBodyLimit, Request, State},
    http::{StatusCode, header},
    middleware::{self, Next},
    response::{IntoResponse, Response},
    routing::{get, post},
};
use sessions::Studio;
use std::{path::PathBuf, sync::Arc, time::Duration};
use tokio::net::TcpListener;

struct Access {
    host: String,
    bearer: String,
}

// Reject unexpected authorities even on requests for static files. Browsers
// receive the token via a URL fragment, never a query parameter or cookie.
async fn guard(State(access): State<Arc<Access>>, req: Request, next: Next) -> Response {
    let headers = req.headers();
    let valid_host = headers
        .get(header::HOST)
        .is_some_and(|v| v == access.host.as_str());
    let valid_origin = headers
        .get(header::ORIGIN)
        .is_none_or(|v| v == format!("http://{}", access.host).as_str());
    let authorized = headers
        .get(header::AUTHORIZATION)
        .is_some_and(|v| v == access.bearer.as_str());
    let mut response = if !valid_host || !valid_origin {
        StatusCode::FORBIDDEN.into_response()
    } else if req.uri().path().starts_with("/api/") && !authorized {
        api::Error(StatusCode::UNAUTHORIZED, "请重新打开终端中最新的完整链接").into_response()
    } else {
        next.run(req).await
    };
    let headers = response.headers_mut();
    headers.insert(header::CACHE_CONTROL, "no-store".parse().unwrap());
    headers.insert(header::REFERRER_POLICY, "no-referrer".parse().unwrap());
    headers.insert(header::X_CONTENT_TYPE_OPTIONS, "nosniff".parse().unwrap());
    headers.insert(header::CONTENT_SECURITY_POLICY,
        "default-src 'self'; frame-ancestors 'none'; base-uri 'none'; object-src 'none'; form-action 'none'; img-src 'self' data:".parse().unwrap());
    response
}

fn routes(studio: Arc<Studio>, access: Access) -> Router {
    Router::new()
        .fallback(get(assets::serve))
        .route("/api/manual", get(api::manual))
        .route("/api/sessions", get(api::list).post(api::create))
        .route("/api/sessions/{id}", get(api::detail).post(api::control))
        .route("/api/sessions/{id}/trace", get(api::trace))
        .route("/api/sessions/{id}/stream", get(stream::events))
        .route("/api/sessions/{id}/tools", get(api::tools))
        .route("/api/sessions/{id}/fork", post(api::fork))
        .layer(DefaultBodyLimit::max(128 * 1024))
        .layer(middleware::from_fn_with_state(Arc::new(access), guard))
        .with_state(studio)
}

fn random_hex<const N: usize>() -> Result<String> {
    use std::fmt::Write;
    let mut bytes = [0; N];
    getrandom::fill(&mut bytes)?;
    let mut s = String::with_capacity(2 * N);
    for byte in bytes {
        write!(s, "{byte:02x}")?;
    }
    Ok(s)
}

#[tokio::main]
async fn main() -> Result<()> {
    let args: Vec<_> = std::env::args().skip(1).collect();
    let usage = "x-studio --demo | x-studio (PROFILE | --deepseek) [DIRECTORY] [PORT]";
    if matches!(args.first().map(String::as_str), Some("-h" | "--help")) {
        println!("{usage}");
        return Ok(());
    }
    ensure!((1..=3).contains(&args.len()), "{usage}");
    let dir = args
        .get(1)
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(".runs/studio"));
    let port: u16 = args
        .get(2)
        .map(|s| s.parse())
        .transpose()
        .context("invalid port")?
        .unwrap_or(0);
    let mut demo = None;
    let (config, dir) = match args[0].as_str() {
        "--demo" => {
            ensure!(args.len() == 1, "{usage}");
            let (temp, config) = demo::Demo::open().await?;
            let dir = temp.0.clone();
            demo = Some(temp);
            eprintln!("临时团队演示，正常退出时删除本次数据。");
            (config, dir)
        }
        "--deepseek" => {
            let mut config: x_app::Config =
                serde_json::from_str(include_str!("../../../profiles/deepseek.json"))?;
            config.options.stream = true;
            (config, dir)
        }
        path => (serde_json::from_slice(&std::fs::read(path)?)?, dir),
    };
    let model = config.model.model.clone();
    let mut app = x_app::Application::new(config)?;
    if demo.is_some() {
        app = app.with_keys(String::new(), String::new());
    } else if args[0] == "--deepseek" {
        let key = std::env::var("DEEPSEEK_API_KEY")
            .or_else(|_| std::env::var("X_KERNEL_API_KEY"))
            .context("set DEEPSEEK_API_KEY")?;
        ensure!(!key.trim().is_empty(), "empty DEEPSEEK_API_KEY");
        app = app.with_keys(key, String::new());
    }
    let studio = Studio::open(app, model, dir).await?;
    let listener = TcpListener::bind(("127.0.0.1", port)).await?;
    let host = listener.local_addr()?.to_string();
    let token = random_hex::<32>()?;
    let access = Access {
        host: host.clone(),
        bearer: format!("Bearer {token}"),
    };
    println!("http://{host}/#token={token}");
    eprintln!("只在本机打开完整链接，请勿分享。按 Ctrl+C 停止。");
    let stop = studio.shutdown.clone();
    axum::serve(listener, routes(studio.clone(), access))
        .with_graceful_shutdown(async move {
            let _ = tokio::signal::ctrl_c().await;
            stop.cancel();
        })
        .await?;
    tokio::time::timeout(Duration::from_secs(15), studio.stop())
        .await
        .context("session shutdown timed out")?;
    Ok(())
}
