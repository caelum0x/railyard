mod admin;
mod link_requests;
mod otp;
mod token;
mod verify;

use axum::{
    routing::{get, post},
    Router,
};

use crate::state::AuthState;

pub fn router(state: AuthState) -> Router {
    Router::new()
        .route("/auth/magic-link", post(link_requests::magic_link))
        .route(
            "/auth/email-verification",
            post(link_requests::email_verification),
        )
        .route("/auth/password-reset", post(link_requests::password_reset))
        .route("/auth/verify", get(verify::verify_link))
        .route("/auth/otp", post(otp::request_otp))
        .route("/auth/otp/verify", post(otp::verify_otp))
        .route("/auth/token/verify", post(token::verify_token))
        .route("/.well-known/jwks.json", get(token::jwks))
        .route(
            "/auth/admin/projects",
            get(admin::list_projects).post(admin::create_project),
        )
        .route(
            "/auth/admin/projects/{id}",
            get(admin::get_project).patch(admin::update_project),
        )
        .with_state(state)
}
