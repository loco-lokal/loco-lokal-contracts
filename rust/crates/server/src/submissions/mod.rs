//! The signed-in submission pages: `SubmissionsController` (show, destroy, and
//! new/create in [`new`]), `SubmissionsArchivedController`,
//! `SubmissionsUnarchiveController`, `SubmissionsResendEmailController`,
//! `SubmissionsDownloadController` and `SubmissionEventsController`.
//!
//! `SubmissionsDebugController` is routed only in development, so
//! `/templates/:id/submissions/debug`-style paths answer 404 on both servers.

pub mod new;

use axum::{
    Router,
    routing::{get, post},
};

use crate::state::AppState;

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/templates/{template_id}/submissions/new", get(new::new))
        .route("/templates/{template_id}/submissions", post(new::create))
}
