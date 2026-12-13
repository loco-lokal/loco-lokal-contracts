//! `ProcessSubmissionExpiredJob`: scheduled on the `rust_jobs` queue for a submission's
//! `expire_at` (its `run_at`), it sends the `submission.expired` webhooks unless the
//! submission was archived, completed or declined, its template was archived, or its
//! `expire_at` changed since (a later job is scheduled for the new time).

use chrono::{DateTime, NaiveDateTime, Utc};
use loco_db::{submissions, templates};
use loco_jobs::{EnqueueOptions, Job};
use serde::{Deserialize, Serialize};

use crate::{
    state::AppState,
    webhooks::{self, EventRecord},
};

/// The event this job sends.
pub const EVENT_TYPE: &str = "submission.expired";

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ProcessSubmissionExpired {
    pub submission_id: i64,
    /// `expire_at.to_i` when the job was scheduled.
    #[serde(default)]
    pub expire_at: Option<i64>,
}

impl Job for ProcessSubmissionExpired {
    const KIND: &'static str = "process_submission_expired";

    type Context = AppState;

    async fn run(self, state: AppState) -> anyhow::Result<()> {
        let Some(submission) = submissions::find(&state.db, self.submission_id).await? else {
            return Ok(());
        };
        if submission.archived_at.is_some() || submission.completed_at.is_some() {
            return Ok(());
        }
        if let Some(template_id) = submission.template_id
            && templates::find(&state.db, template_id)
                .await?
                .is_some_and(|t| t.archived_at.is_some())
        {
            return Ok(());
        }
        if submissions::submitters_for(&state.db, &[submission.id])
            .await?
            .iter()
            .any(|s| s.declined_at.is_some())
        {
            return Ok(());
        }
        if let Some(expected) = self.expire_at
            && submission.expire_at.map(timestamp) != Some(expected)
        {
            return Ok(());
        }
        webhooks::enqueue_events(
            &state,
            EVENT_TYPE,
            &[EventRecord {
                id: submission.id,
                account_id: submission.account_id,
            }],
        )
        .await
    }
}

/// `Time#to_i` of a stored (UTC) time.
fn timestamp(at: NaiveDateTime) -> i64 {
    at.and_utc().timestamp()
}

/// `ProcessSubmissionExpiredJob.perform_at(expire_at, 'submission_id' => …, 'expire_at' => expire_at.to_i)`.
pub async fn schedule(
    state: &AppState,
    submission_id: i64,
    expire_at: NaiveDateTime,
) -> anyhow::Result<()> {
    let run_at: DateTime<Utc> = expire_at.and_utc();
    loco_jobs::enqueue(
        &state.db,
        &ProcessSubmissionExpired {
            submission_id,
            expire_at: Some(timestamp(expire_at)),
        },
        EnqueueOptions {
            run_at: Some(run_at),
        },
    )
    .await?;
    Ok(())
}

/// Like [`schedule`], logging instead of failing the request.
pub async fn schedule_later(state: &AppState, submission_id: i64, expire_at: NaiveDateTime) {
    if let Err(err) = schedule(state, submission_id, expire_at).await {
        tracing::error!(
            error = format!("{err:#}"),
            submission_id,
            "scheduling the submission expiration failed"
        );
    }
}
