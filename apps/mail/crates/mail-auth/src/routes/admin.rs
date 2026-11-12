//! Project admin, guarded by `AUTH_ADMIN_TOKEN`.

use axum::{
    extract::{Path, State},
    http::StatusCode,
    Json,
};
use uuid::Uuid;

use crate::{
    admin_auth::AdminAuth,
    error::AuthError,
    projects::{self, NewProject, Project, ProjectPatch},
    state::AuthState,
};

pub async fn list_projects(
    _: AdminAuth,
    State(state): State<AuthState>,
) -> Result<Json<Vec<Project>>, AuthError> {
    Ok(Json(projects::list(&state.pool).await?))
}

pub async fn create_project(
    _: AdminAuth,
    State(state): State<AuthState>,
    Json(body): Json<NewProject>,
) -> Result<(StatusCode, Json<Project>), AuthError> {
    let project = projects::create(&state.pool, body).await?;
    tracing::info!(project = %project.slug, id = %project.id, "project created");
    Ok((StatusCode::CREATED, Json(project)))
}

pub async fn get_project(
    _: AdminAuth,
    State(state): State<AuthState>,
    Path(id): Path<Uuid>,
) -> Result<Json<Project>, AuthError> {
    Ok(Json(projects::get(&state.pool, id).await?))
}

pub async fn update_project(
    _: AdminAuth,
    State(state): State<AuthState>,
    Path(id): Path<Uuid>,
    Json(body): Json<ProjectPatch>,
) -> Result<Json<Project>, AuthError> {
    let project = projects::update(&state.pool, id, body).await?;
    tracing::info!(project = %project.slug, id = %project.id, "project updated");
    Ok(Json(project))
}
