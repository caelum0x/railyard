//! The customer dashboard: static files (`index.html`, `styles.css`,
//! `config.js`, `js/**`) served under `/dashboard` from `DASHBOARD_DIR`
//! (default `apps/mail/dashboard`, the path when the binary runs from the
//! railyard checkout root). Hash routing means one `index.html` serves every
//! screen; the dashboard talks to the API on the same origin, so no CORS.
//!
//! Dev-only files that sit in the same directory (`mock/`, `MOUNT.md`) are
//! never served.

use axum::body::Body;
use axum::http::{Request, StatusCode};
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use axum::Router;
use tower_http::services::ServeDir;

use crate::env::or as env_or;

/// Env var naming the directory with the dashboard files.
pub const DIR_ENV: &str = "DASHBOARD_DIR";
/// Default location relative to the process working directory.
pub const DEFAULT_DIR: &str = "apps/mail/dashboard";

/// Path prefixes (relative to the dashboard root) that must not be served.
const PRIVATE_PREFIXES: [&str; 2] = ["/mock", "/MOUNT.md"];

/// Directory the dashboard is served from (`DASHBOARD_DIR` or the default).
pub fn dir() -> String {
    env_or(DIR_ENV, DEFAULT_DIR)
}

fn is_private(path: &str) -> bool {
    PRIVATE_PREFIXES.iter().any(|p| {
        path == *p || path.starts_with(&format!("{p}/")) || path.starts_with(&format!("{p}?"))
    })
}

async fn deny_private(req: Request<Body>, next: Next) -> Response {
    if is_private(req.uri().path()) {
        return StatusCode::NOT_FOUND.into_response();
    }
    next.run(req).await
}

/// A service for `app.nest_service("/dashboard", dashboard::service())`.
/// The nested router sees paths relative to `/dashboard`.
pub fn service() -> Router {
    Router::new()
        .fallback_service(ServeDir::new(dir()))
        .layer(middleware::from_fn(deny_private))
}
