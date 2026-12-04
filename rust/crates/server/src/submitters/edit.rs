//! `SubmittersController#edit` (the edit recipient modal) and `#update`.

use axum::response::{IntoResponse, Response};

/// `GET /submitters/:id/edit`.
pub async fn edit() -> Response {
    crate::api::unprocessable("The edit recipient modal is not supported yet").into_response()
}

/// `PUT`/`PATCH /submitters/:id`.
pub async fn update() -> Response {
    crate::api::unprocessable("Updating recipients is not supported yet").into_response()
}
