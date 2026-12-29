//! Local, single-user session console. Assets ship inside the executable.
#![forbid(unsafe_code)]
mod api;
#[cfg(unix)]
mod approvals;
mod assets;
#[cfg(unix)]
mod background;
mod demo;
mod launch;
mod office;
mod providers;
mod sessions;
mod stream;
use anyhow::{Context, Result};
use axum::{
    Router,
    extract::{DefaultBodyLimit, Request, State},
    http::{StatusCode, header},
    middleware::{self, Next},
    response::{IntoResponse, Response},
    routing::{get, post},
};
use sessions::Studio;
use std::{sync::Arc, time::Duration};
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
    let router = Router::new();
    #[cfg(unix)]
    let router = router.merge(approvals::routes());
    router
        .fallback(get(assets::serve))
        .route("/api/manual", get(api::manual))
        .route("/api/sessions", get(api::list).post(api::create))
        .route("/api/sessions/{id}", get(api::detail).post(api::control))
        .route("/api/sessions/{id}/trace", get(api::trace))
        .route("/api/sessions/{id}/schedule", get(api::schedule))
        .route("/api/sessions/{id}/mtrace", get(api::mtrace))
        .route("/api/sessions/{id}/stream", get(stream::events))
        .route("/api/sessions/{id}/tools", get(api::tools))
        .route("/api/sessions/{id}/fork", post(api::fork))
        .merge(providers::routes())
        .merge(office::routes())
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
    if matches!(args.first().map(String::as_str), Some("-h" | "--help")) {
        println!("{}", launch::USAGE);
        return Ok(());
    }
    #[cfg(unix)]
    if background::command(&args).await? {
        return Ok(());
    }
    #[cfg(unix)]
    let daemon = args.first().is_some_and(|s| s == "--background-child");
    #[cfg(unix)]
    if daemon {
        rustix::process::setsid()?;
        if let Err(e) = serve(args.into_iter().skip(1).collect(), true).await {
            println!("Studio startup failed: {e:#}");
            return Err(e);
        }
        return Ok(());
    }
    serve(args, false).await
}

async fn serve(args: Vec<String>, daemon: bool) -> Result<()> {
    let _telemetry = x_telemetry::init("x-studio")?;
    let launch = launch::Launch::parse(args, daemon).await?;
    #[cfg(unix)]
    let dir = launch.dir.clone();
    let studio = Studio::open(
        launch.apps,
        launch.dir,
        launch.setup,
        launch.chat,
        launch.session_tools,
        launch.review_root,
        launch.review_commands,
    )
    .await?;
    let port = launch.port;
    let listener = TcpListener::bind(("127.0.0.1", port)).await?;
    let host = listener.local_addr()?.to_string();
    let token = random_hex::<32>()?;
    let access = Access {
        host: host.clone(),
        bearer: format!("Bearer {token}"),
    };
    let url = format!("http://{host}/#token={token}");
    #[cfg(unix)]
    let _socket = if daemon {
        Some(background::serve(
            &dir,
            url.clone(),
            studio.shutdown.clone(),
        )?)
    } else {
        None
    };
    println!("{url}");
    eprintln!("只在本机打开完整链接，请勿分享。按 Ctrl+C 停止。");
    let stop = studio.shutdown.clone();
    axum::serve(listener, routes(studio.clone(), access))
        .with_graceful_shutdown(async move {
            #[cfg(unix)]
            let terminate = async {
                if let Ok(mut sig) =
                    tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
                {
                    sig.recv().await;
                } else {
                    std::future::pending::<()>().await;
                }
            };
            #[cfg(not(unix))]
            let terminate = std::future::pending::<()>();
            tokio::select! {_=tokio::signal::ctrl_c()=>(),_=terminate=>(),_=stop.cancelled()=>()}

            stop.cancel();
        })
        .await?;
    tokio::time::timeout(Duration::from_secs(15), studio.stop())
        .await
        .context("session shutdown timed out")?;
    Ok(())
}
