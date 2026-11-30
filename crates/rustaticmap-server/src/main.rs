// SPDX-License-Identifier: AGPL-3.0-only

//! HTTP service that renders static map snapshots on demand.

use std::sync::Arc;
use std::time::Instant;

use axum::Router;
use axum::body::Body;
use axum::extract::{Query, Request as HttpRequest, State};
use axum::http::{HeaderValue, StatusCode, header};
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use http_body::Body as _;
use rustaticmap::{Error, OutputFormat, RenderOptions, Request, Result, encode, render_blocking};
use tokio::sync::{OwnedSemaphorePermit, Semaphore, TryAcquireError};

/// Upper bound on an HTTP request's output pixels.
const MAX_HTTP_SIZE: u32 = 2048;
/// Address the HTTP server listens on.
const BIND_ADDRESS: &str = "127.0.0.1:8080";
/// Maximum number of requests waiting for the renderer.
const MAX_QUEUED: usize = 100;

/// Serializes renders and bounds how many requests may wait for one.
///
/// A request takes a queue slot first: when none are left, the queue is full
/// and the request is rejected. It then waits for the single render permit and
/// drops its queue slot as soon as it becomes the active render.
struct Admission {
    /// Slots for requests waiting behind the active render.
    queued: Arc<Semaphore>,
    /// The single slot that serializes renders.
    rendering: Arc<Semaphore>,
}

impl Admission {
    fn new() -> Self {
        Self {
            queued: Arc::new(Semaphore::new(MAX_QUEUED)),
            rendering: Arc::new(Semaphore::new(1)),
        }
    }

    /// Waits for the renderer, or fails immediately if the queue is full.
    async fn acquire(&self) -> Result<OwnedSemaphorePermit> {
        let queue_slot = self.enqueue()?;
        let permit = self
            .rendering
            .clone()
            .acquire_owned()
            .await
            .map_err(|_| Error::Internal("render semaphore is closed".to_owned()))?;
        // This request is the active render now, so it no longer counts as
        // queued. The freed slot lets another request start waiting.
        drop(queue_slot);
        Ok(permit)
    }

    /// Takes a queue slot without waiting for the renderer.
    fn enqueue(&self) -> Result<OwnedSemaphorePermit> {
        self.queued
            .clone()
            .try_acquire_owned()
            .map_err(|error| match error {
                TryAcquireError::NoPermits => Error::QueueFull,
                TryAcquireError::Closed => Error::Internal("queue semaphore is closed".to_owned()),
            })
    }
}

fn main() -> std::io::Result<()> {
    // MapLibre asks EGL for the default display, which fails on a headless
    // host. Mesa selects the surfaceless platform from this variable, so set
    // it before the renderer initializes EGL. An explicit value still wins.
    if std::env::var_os("EGL_PLATFORM").is_none() {
        // SAFETY: this runs at the start of main, before any threads are spawned.
        unsafe { std::env::set_var("EGL_PLATFORM", "surfaceless") };
    }

    // Mesa keeps its shader cache under XDG_CACHE_HOME. systemd exposes the
    // unit's managed CacheDirectory as CACHE_DIRECTORY, so point Mesa there.
    if std::env::var_os("XDG_CACHE_HOME").is_none()
        && let Some(cache) = std::env::var_os("CACHE_DIRECTORY")
    {
        // SAFETY: this runs at the start of main, before any threads are spawned.
        unsafe { std::env::set_var("XDG_CACHE_HOME", cache) };
    }

    // One worker is enough: renders are serialized by `Admission` and run on
    // the blocking pool, so extra workers would only add context switches.
    tokio::runtime::Builder::new_multi_thread()
        .worker_threads(1)
        .enable_all()
        .build()?
        .block_on(run())
}

async fn run() -> std::io::Result<()> {
    env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("info")).init();

    log::info!("starting rustaticmap server (bind={BIND_ADDRESS})");

    let app = Router::new()
        .route("/", get(static_map))
        .route("/static", get(static_map))
        .route("/staticmap", get(static_map))
        .layer(middleware::from_fn(log_request))
        .with_state(Arc::new(Admission::new()));

    let listener = tokio::net::TcpListener::bind(BIND_ADDRESS).await?;
    axum::serve(listener, app)
        .with_graceful_shutdown(shutdown_signal())
        .await
}

/// Resolves on SIGINT or SIGTERM so in-flight renders can finish before exit.
async fn shutdown_signal() {
    let ctrl_c = async {
        let _ = tokio::signal::ctrl_c().await;
    };
    #[cfg(unix)]
    let terminate = async {
        match tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate()) {
            Ok(mut signal) => {
                signal.recv().await;
            }
            Err(_) => std::future::pending::<()>().await,
        }
    };
    #[cfg(not(unix))]
    let terminate = std::future::pending::<()>();

    tokio::select! {
        () = ctrl_c => {},
        () = terminate => {},
    }
}

async fn static_map(
    State(admission): State<Arc<Admission>>,
    Query(query): Query<Request>,
) -> Response {
    match render_map(&admission, query).await {
        Ok(response) => response,
        Err(error) => error_response(error),
    }
}

async fn render_map(admission: &Admission, query: Request) -> Result<Response> {
    let (options, format) = prepare_request(query)?;

    // Queue instead of rejecting on the first busy render, but cap the queue so
    // a slow render cannot build an unbounded backlog. The permit is moved into
    // the blocking task, which keeps it held even if the request future is
    // dropped while the render is still running.
    let permit = admission.acquire().await?;

    let data = tokio::task::spawn_blocking(move || -> Result<Vec<u8>> {
        let _permit = permit;
        let image = render_blocking(&options)?;
        encode(image, format)
    })
    .await
    .map_err(|error| Error::Internal(format!("render worker failed: {error}")))??;

    let mut response = Response::new(Body::from(data));
    response.headers_mut().insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static(content_type(format)),
    );
    response.headers_mut().insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static("public, max-age=300"),
    );
    Ok(response)
}

/// Applies the library's defaults and enforces the HTTP size cap.
fn prepare_request(request: Request) -> Result<(RenderOptions, OutputFormat)> {
    let (options, format) = request.prepare()?;
    if options.width > MAX_HTTP_SIZE || options.height > MAX_HTTP_SIZE {
        return Err(Error::InvalidOptions(format!(
            "width and height are limited to {MAX_HTTP_SIZE} pixels"
        )));
    }
    Ok((options, format))
}

fn content_type(format: OutputFormat) -> &'static str {
    match format {
        OutputFormat::Png => "image/png",
        OutputFormat::Jpeg { .. } => "image/jpeg",
    }
}

/// Logs one line per request, mirroring the previous access log.
async fn log_request(request: HttpRequest, next: Next) -> Response {
    let start = Instant::now();
    let method = request.method().clone();
    let uri = request.uri().clone();
    let version = request.version();
    let client = request
        .headers()
        .get("x-forwarded-for")
        .and_then(|value| value.to_str().ok())
        .unwrap_or("-")
        .to_owned();

    let response = next.run(request).await;

    let bytes = response
        .body()
        .size_hint()
        .exact()
        .map_or_else(|| "-".to_owned(), |size| size.to_string());
    log::info!(
        "{client} \"{method} {uri} {version:?}\" {} {bytes} {}ms",
        response.status(),
        start.elapsed().as_millis()
    );
    response
}

fn error_response(error: Error) -> Response {
    let status = match error {
        Error::InvalidOptions(_) | Error::UnknownStyle(_) => StatusCode::BAD_REQUEST,
        Error::QueueFull => StatusCode::SERVICE_UNAVAILABLE,
        Error::StyleLoad(_) | Error::Render(_) | Error::Image(_) | Error::Internal(_) => {
            StatusCode::INTERNAL_SERVER_ERROR
        }
    };
    if status == StatusCode::SERVICE_UNAVAILABLE {
        log::debug!("render rejected: {error}");
    } else if status.is_server_error() {
        log::error!("render failed: {error}");
    }

    let mut response = (status, error.to_string()).into_response();
    if status == StatusCode::SERVICE_UNAVAILABLE {
        response
            .headers_mut()
            .insert(header::RETRY_AFTER, HeaderValue::from_static("1"));
    }
    response
}

#[cfg(test)]
mod test {
    use super::*;
    use rustaticmap::OpenFreeMapStyle;

    fn parse_query(query: &str) -> Request {
        let uri: axum::http::Uri = format!("/?{query}").parse().expect("valid URI");
        Query::<Request>::try_from_uri(&uri).expect("valid query").0
    }

    #[test]
    fn applies_query_defaults() {
        let query = parse_query("lat=7.95&lon=98.35");
        assert_eq!(query.zoom, None);
        assert_eq!(query.width, None);
        assert_eq!(query.height, None);
        assert_eq!(query.bearing, 0.0);
        assert_eq!(query.pitch, 0.0);
        assert_eq!(query.style, "liberty");
        assert_eq!(query.format, "png");
        assert_eq!(query.quality, None);

        let world = parse_query("");
        assert_eq!(world.lat, None);
        assert_eq!(world.lon, None);
    }

    #[test]
    fn prepares_http_requests_with_standard_defaults() {
        let (options, format) = prepare_request(parse_query("lat=7.95&lon=98.35")).unwrap();
        assert_eq!(format, OutputFormat::Png);
        assert_eq!(options.width, 1200);
        assert_eq!(options.height, 630);
        assert_eq!(options.zoom, 10.0);
    }

    #[test]
    fn rejects_large_http_output() {
        for query in ["width=2049", "height=2049"] {
            let request = parse_query(&format!("lat=7.95&lon=98.35&{query}"));
            assert!(prepare_request(request).is_err());
        }
        assert!(prepare_request(parse_query("width=2049")).is_err());
    }

    #[test]
    fn returns_content_types() {
        assert_eq!(content_type(OutputFormat::Png), "image/png");
        assert_eq!(
            content_type(OutputFormat::Jpeg { quality: 85 }),
            "image/jpeg"
        );
    }

    #[test]
    fn maps_error_statuses() {
        assert_eq!(
            error_response(Error::InvalidOptions("bad".to_owned())).status(),
            StatusCode::BAD_REQUEST
        );
        assert_eq!(
            error_response(Error::UnknownStyle(
                "nope".parse::<OpenFreeMapStyle>().unwrap_err()
            ))
            .status(),
            StatusCode::BAD_REQUEST
        );
        assert_eq!(
            error_response(Error::Internal("boom".to_owned())).status(),
            StatusCode::INTERNAL_SERVER_ERROR
        );
        assert_eq!(
            error_response(Error::QueueFull).status(),
            StatusCode::SERVICE_UNAVAILABLE
        );
    }

    #[test]
    fn asks_full_queue_clients_to_retry() {
        let response = error_response(Error::QueueFull);
        assert_eq!(
            response
                .headers()
                .get("retry-after")
                .expect("full-queue responses set Retry-After")
                .to_str()
                .unwrap(),
            "1"
        );
    }

    #[test]
    fn bounds_the_render_queue() {
        let admission = Admission::new();
        let mut slots = Vec::new();
        for _ in 0..MAX_QUEUED {
            slots.push(admission.enqueue().expect("queue slot available"));
        }
        assert!(matches!(admission.enqueue(), Err(Error::QueueFull)));
        drop(slots);
        assert!(admission.enqueue().is_ok());
    }

    #[test]
    fn active_render_does_not_hold_a_queue_slot() {
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap()
            .block_on(async {
                let admission = Admission::new();
                let active = admission.acquire().await.unwrap();

                // The full queue is available even while one render is running.
                let mut slots = Vec::new();
                for _ in 0..MAX_QUEUED {
                    slots.push(admission.enqueue().expect("queue slot available"));
                }

                drop(slots);
                drop(active);
                drop(
                    admission
                        .acquire()
                        .await
                        .expect("render slot is free again"),
                );
            });
    }
}
