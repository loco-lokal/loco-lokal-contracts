//! The signed-in submitter endpoints: `SubmittersController` (edit/update in [`edit`]),
//! `SubmittersSendEmailController`, `SubmittersResubmitController` and
//! `SubmittersAutocompleteController`.

pub mod edit;

use axum::{Router, routing::get};

use crate::state::AppState;

/// Paths under `/submitters/:id` use `{key}`, the name `/submitters/{key}/download`
/// (`signing::downloads`) gives that segment.
pub fn router() -> Router<AppState> {
    Router::new()
        .route("/submitters/{key}/edit", get(edit::edit))
        .route(
            "/submitters/{key}",
            axum::routing::put(edit::update).patch(edit::update),
        )
}
