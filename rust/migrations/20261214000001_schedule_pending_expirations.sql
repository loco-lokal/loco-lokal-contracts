-- Cutover from Rails: Sidekiq kept the `ProcessSubmissionExpiredJob`s scheduled for each
-- submission's `expire_at` in Redis, which the Rust server does not read. Schedule them
-- again on `rust_jobs`, as `expiration::schedule` does (`ProcessSubmissionExpired`, the
-- `default` queue, 25 attempts, `run_at` = `expire_at`), for submissions that expire later
-- and can still expire. The job checks the submission again when it runs.
--
-- Submissions the Rust server already scheduled keep their job. On an empty database this
-- inserts nothing.
INSERT INTO rust_jobs (queue, kind, payload, max_attempts, run_at)
SELECT 'default',
       'process_submission_expired',
       jsonb_build_object(
         'submission_id', s.id,
         'expire_at', floor(extract(epoch FROM s.expire_at))::bigint
       ),
       25,
       s.expire_at AT TIME ZONE 'UTC'
FROM public.submissions s
WHERE s.expire_at > (now() AT TIME ZONE 'UTC')
  AND s.archived_at IS NULL
  AND s.completed_at IS NULL
  AND NOT EXISTS (
    SELECT 1
    FROM rust_jobs j
    WHERE j.kind = 'process_submission_expired'
      AND j.failed_at IS NULL
      AND (j.payload ->> 'submission_id')::bigint = s.id
  )
ORDER BY s.id;
