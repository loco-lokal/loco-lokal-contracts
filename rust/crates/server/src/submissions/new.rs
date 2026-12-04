//! `SubmissionsController#new` (the add recipients modal) and `#create`.

use axum::response::{IntoResponse, Response};

/// `GET /templates/:template_id/submissions/new`.
pub async fn new() -> Response {
    crate::api::unprocessable("The add recipients modal is not supported yet").into_response()
}

/// `POST /templates/:template_id/submissions`.
pub async fn create() -> Response {
    crate::api::unprocessable("Adding recipients is not supported yet").into_response()
}
