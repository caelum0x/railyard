//! HTTP surface.
//!
//! | Method + path | Purpose | Auth |
//! |---|---|---|
//! | `POST /hooks/supabase/{slug}` | Supabase Send Email Hook endpoint | Standard Webhooks signature |
//! | `POST /hooks/projects` | create a project (returns `hook_secret` + `endpoint_path`) | `sk_` full access |
//! | `GET /hooks/projects`, `GET/PATCH/DELETE /hooks/projects/{id}` | manage projects | `sk_` full access |
//! | `GET /hooks/projects/{id}/deliveries?limit` | recent hook calls | `sk_` full access |
//! | `GET /hooks/projects/{id}/preview/{email_action_type}` | render a template with sample data | `sk_` full access |

pub mod admin;
pub mod hook;

use axum::routing::{get, post};
use axum::Router;

use crate::HookState;

pub fn router() -> Router<HookState> {
    Router::new()
        .route("/hooks/supabase/{slug}", post(hook::receive))
        .route("/hooks/projects", post(admin::create).get(admin::list))
        .route(
            "/hooks/projects/{id}",
            get(admin::get_one).patch(admin::update).delete(admin::delete),
        )
        .route("/hooks/projects/{id}/deliveries", get(admin::deliveries))
        .route(
            "/hooks/projects/{id}/preview/{action_type}",
            get(admin::preview),
        )
}
