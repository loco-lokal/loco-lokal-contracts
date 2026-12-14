-- Baseline: the schema Rails migrations had built up to version 20261025120002 (the last
-- Rails migration, `db/schema.rb`), with Rails' `schema_migrations` and
-- `ar_internal_metadata` rows. From here on, schema changes are new files in this folder.
--
-- On an empty database this creates the schema. A database Rails has migrated to this
-- version already has it: `loco_db::migrate` then records this migration as applied without
-- running it (see `crates/db/src/lib.rs`). Never edit this file: sqlx checks its checksum.
--
-- Generated once from the former `rust/schema/baseline.sql` (pg_dump of the Rails-migrated
-- dev database), without pg_dump's session settings (`SET ...`, the empty `search_path`,
-- PostgreSQL 17's `transaction_timeout`) and the extension comment, so that it runs inside
-- sqlx's transaction on PostgreSQL 16 and later. Every name is schema-qualified.

--
-- Name: btree_gin; Type: EXTENSION; Schema: -; Owner: -
--

CREATE EXTENSION IF NOT EXISTS btree_gin WITH SCHEMA public;

--
-- Name: access_tokens; Type: TABLE; Schema: public; Owner: -
--

CREATE TABLE public.access_tokens (
    id bigint NOT NULL,
    user_id bigint NOT NULL,
    token text NOT NULL,
    sha256 character varying NOT NULL,
    created_at timestamp(6) without time zone NOT NULL,
    updated_at timestamp(6) without time zone NOT NULL
);

--
-- Name: access_tokens_id_seq; Type: SEQUENCE; Schema: public; Owner: -
--

CREATE SEQUENCE public.access_tokens_id_seq
    START WITH 1
    INCREMENT BY 1
    NO MINVALUE
    NO MAXVALUE
    CACHE 1;

--
-- Name: access_tokens_id_seq; Type: SEQUENCE OWNED BY; Schema: public; Owner: -
--

ALTER SEQUENCE public.access_tokens_id_seq OWNED BY public.access_tokens.id;

--
-- Name: account_accesses; Type: TABLE; Schema: public; Owner: -
--

CREATE TABLE public.account_accesses (
    id bigint NOT NULL,
    account_id bigint NOT NULL,
    user_id bigint NOT NULL,
    created_at timestamp(6) without time zone NOT NULL,
    updated_at timestamp(6) without time zone NOT NULL
);

--
-- Name: account_accesses_id_seq; Type: SEQUENCE; Schema: public; Owner: -
--

CREATE SEQUENCE public.account_accesses_id_seq
    START WITH 1
    INCREMENT BY 1
    NO MINVALUE
    NO MAXVALUE
    CACHE 1;

--
-- Name: account_accesses_id_seq; Type: SEQUENCE OWNED BY; Schema: public; Owner: -
--

ALTER SEQUENCE public.account_accesses_id_seq OWNED BY public.account_accesses.id;

--
-- Name: account_configs; Type: TABLE; Schema: public; Owner: -
--

CREATE TABLE public.account_configs (
    id bigint NOT NULL,
    account_id bigint NOT NULL,
    key character varying NOT NULL,
    value text NOT NULL,
    created_at timestamp(6) without time zone NOT NULL,
    updated_at timestamp(6) without time zone NOT NULL
);

--
-- Name: account_configs_id_seq; Type: SEQUENCE; Schema: public; Owner: -
--

CREATE SEQUENCE public.account_configs_id_seq
    START WITH 1
    INCREMENT BY 1
    NO MINVALUE
    NO MAXVALUE
    CACHE 1;

--
-- Name: account_configs_id_seq; Type: SEQUENCE OWNED BY; Schema: public; Owner: -
--

ALTER SEQUENCE public.account_configs_id_seq OWNED BY public.account_configs.id;

--
-- Name: account_linked_accounts; Type: TABLE; Schema: public; Owner: -
--

CREATE TABLE public.account_linked_accounts (
    id bigint NOT NULL,
    account_id bigint NOT NULL,
    linked_account_id bigint NOT NULL,
    account_type text NOT NULL,
    created_at timestamp(6) without time zone NOT NULL,
    updated_at timestamp(6) without time zone NOT NULL
);

--
-- Name: account_linked_accounts_id_seq; Type: SEQUENCE; Schema: public; Owner: -
--

CREATE SEQUENCE public.account_linked_accounts_id_seq
    START WITH 1
    INCREMENT BY 1
    NO MINVALUE
    NO MAXVALUE
    CACHE 1;

--
-- Name: account_linked_accounts_id_seq; Type: SEQUENCE OWNED BY; Schema: public; Owner: -
--

ALTER SEQUENCE public.account_linked_accounts_id_seq OWNED BY public.account_linked_accounts.id;

--
-- Name: accounts; Type: TABLE; Schema: public; Owner: -
--

CREATE TABLE public.accounts (
    id bigint NOT NULL,
    name character varying NOT NULL,
    timezone character varying NOT NULL,
    locale character varying NOT NULL,
    created_at timestamp(6) without time zone NOT NULL,
    updated_at timestamp(6) without time zone NOT NULL,
    uuid character varying NOT NULL,
    archived_at timestamp(6) without time zone
);

--
-- Name: accounts_id_seq; Type: SEQUENCE; Schema: public; Owner: -
--

CREATE SEQUENCE public.accounts_id_seq
    START WITH 1
    INCREMENT BY 1
    NO MINVALUE
    NO MAXVALUE
    CACHE 1;

--
-- Name: accounts_id_seq; Type: SEQUENCE OWNED BY; Schema: public; Owner: -
--

ALTER SEQUENCE public.accounts_id_seq OWNED BY public.accounts.id;

--
-- Name: active_storage_attachments; Type: TABLE; Schema: public; Owner: -
--

CREATE TABLE public.active_storage_attachments (
    id bigint NOT NULL,
    name character varying NOT NULL,
    uuid character varying NOT NULL,
    record_type character varying NOT NULL,
    record_id bigint NOT NULL,
    blob_id bigint NOT NULL,
    created_at timestamp(6) without time zone NOT NULL
);

--
-- Name: active_storage_attachments_id_seq; Type: SEQUENCE; Schema: public; Owner: -
--

CREATE SEQUENCE public.active_storage_attachments_id_seq
    START WITH 1
    INCREMENT BY 1
    NO MINVALUE
    NO MAXVALUE
    CACHE 1;

--
-- Name: active_storage_attachments_id_seq; Type: SEQUENCE OWNED BY; Schema: public; Owner: -
--

ALTER SEQUENCE public.active_storage_attachments_id_seq OWNED BY public.active_storage_attachments.id;

--
-- Name: active_storage_blobs; Type: TABLE; Schema: public; Owner: -
--

CREATE TABLE public.active_storage_blobs (
    id bigint NOT NULL,
    key character varying NOT NULL,
    filename character varying NOT NULL,
    content_type character varying,
    metadata text,
    service_name character varying NOT NULL,
    byte_size bigint NOT NULL,
    checksum character varying,
    created_at timestamp(6) without time zone NOT NULL,
    uuid character varying
);

--
-- Name: active_storage_blobs_id_seq; Type: SEQUENCE; Schema: public; Owner: -
--

CREATE SEQUENCE public.active_storage_blobs_id_seq
    START WITH 1
    INCREMENT BY 1
    NO MINVALUE
    NO MAXVALUE
    CACHE 1;

--
-- Name: active_storage_blobs_id_seq; Type: SEQUENCE OWNED BY; Schema: public; Owner: -
--

ALTER SEQUENCE public.active_storage_blobs_id_seq OWNED BY public.active_storage_blobs.id;

--
-- Name: active_storage_variant_records; Type: TABLE; Schema: public; Owner: -
--

CREATE TABLE public.active_storage_variant_records (
    id bigint NOT NULL,
    blob_id bigint NOT NULL,
    variation_digest character varying NOT NULL
);

--
-- Name: active_storage_variant_records_id_seq; Type: SEQUENCE; Schema: public; Owner: -
--

CREATE SEQUENCE public.active_storage_variant_records_id_seq
    START WITH 1
    INCREMENT BY 1
    NO MINVALUE
    NO MAXVALUE
    CACHE 1;

--
-- Name: active_storage_variant_records_id_seq; Type: SEQUENCE OWNED BY; Schema: public; Owner: -
--

ALTER SEQUENCE public.active_storage_variant_records_id_seq OWNED BY public.active_storage_variant_records.id;

--
-- Name: ar_internal_metadata; Type: TABLE; Schema: public; Owner: -
--

CREATE TABLE public.ar_internal_metadata (
    key character varying NOT NULL,
    value character varying,
    created_at timestamp(6) without time zone NOT NULL,
    updated_at timestamp(6) without time zone NOT NULL
);

--
-- Name: completed_documents; Type: TABLE; Schema: public; Owner: -
--

CREATE TABLE public.completed_documents (
    id bigint NOT NULL,
    submitter_id bigint NOT NULL,
    sha256 character varying NOT NULL,
    created_at timestamp(6) without time zone NOT NULL,
    updated_at timestamp(6) without time zone NOT NULL
);

--
-- Name: completed_documents_id_seq; Type: SEQUENCE; Schema: public; Owner: -
--

CREATE SEQUENCE public.completed_documents_id_seq
    START WITH 1
    INCREMENT BY 1
    NO MINVALUE
    NO MAXVALUE
    CACHE 1;

--
-- Name: completed_documents_id_seq; Type: SEQUENCE OWNED BY; Schema: public; Owner: -
--

ALTER SEQUENCE public.completed_documents_id_seq OWNED BY public.completed_documents.id;

--
-- Name: completed_submitters; Type: TABLE; Schema: public; Owner: -
--

CREATE TABLE public.completed_submitters (
    id bigint NOT NULL,
    submitter_id bigint NOT NULL,
    submission_id bigint NOT NULL,
    account_id bigint NOT NULL,
    template_id bigint,
    source character varying NOT NULL,
    sms_count integer NOT NULL,
    completed_at timestamp(6) without time zone NOT NULL,
    created_at timestamp(6) without time zone NOT NULL,
    updated_at timestamp(6) without time zone NOT NULL,
    verification_method character varying,
    is_first boolean
);

--
-- Name: completed_submitters_id_seq; Type: SEQUENCE; Schema: public; Owner: -
--

CREATE SEQUENCE public.completed_submitters_id_seq
    START WITH 1
    INCREMENT BY 1
    NO MINVALUE
    NO MAXVALUE
    CACHE 1;

--
-- Name: completed_submitters_id_seq; Type: SEQUENCE OWNED BY; Schema: public; Owner: -
--

ALTER SEQUENCE public.completed_submitters_id_seq OWNED BY public.completed_submitters.id;

--
-- Name: console1984_commands; Type: TABLE; Schema: public; Owner: -
--

CREATE TABLE public.console1984_commands (
    id bigint NOT NULL,
    statements text,
    sensitive_access_id bigint,
    session_id bigint NOT NULL,
    created_at timestamp(6) without time zone NOT NULL,
    updated_at timestamp(6) without time zone NOT NULL
);

--
-- Name: console1984_commands_id_seq; Type: SEQUENCE; Schema: public; Owner: -
--

CREATE SEQUENCE public.console1984_commands_id_seq
    START WITH 1
    INCREMENT BY 1
    NO MINVALUE
    NO MAXVALUE
    CACHE 1;

--
-- Name: console1984_commands_id_seq; Type: SEQUENCE OWNED BY; Schema: public; Owner: -
--

ALTER SEQUENCE public.console1984_commands_id_seq OWNED BY public.console1984_commands.id;

--
-- Name: console1984_sensitive_accesses; Type: TABLE; Schema: public; Owner: -
--

CREATE TABLE public.console1984_sensitive_accesses (
    id bigint NOT NULL,
    justification text,
    session_id bigint NOT NULL,
    created_at timestamp(6) without time zone NOT NULL,
    updated_at timestamp(6) without time zone NOT NULL
);

--
-- Name: console1984_sensitive_accesses_id_seq; Type: SEQUENCE; Schema: public; Owner: -
--

CREATE SEQUENCE public.console1984_sensitive_accesses_id_seq
    START WITH 1
    INCREMENT BY 1
    NO MINVALUE
    NO MAXVALUE
    CACHE 1;

--
-- Name: console1984_sensitive_accesses_id_seq; Type: SEQUENCE OWNED BY; Schema: public; Owner: -
--

ALTER SEQUENCE public.console1984_sensitive_accesses_id_seq OWNED BY public.console1984_sensitive_accesses.id;

--
-- Name: console1984_sessions; Type: TABLE; Schema: public; Owner: -
--

CREATE TABLE public.console1984_sessions (
    id bigint NOT NULL,
    reason text,
    user_id bigint NOT NULL,
    created_at timestamp(6) without time zone NOT NULL,
    updated_at timestamp(6) without time zone NOT NULL
);

--
-- Name: console1984_sessions_id_seq; Type: SEQUENCE; Schema: public; Owner: -
--

CREATE SEQUENCE public.console1984_sessions_id_seq
    START WITH 1
    INCREMENT BY 1
    NO MINVALUE
    NO MAXVALUE
    CACHE 1;

--
-- Name: console1984_sessions_id_seq; Type: SEQUENCE OWNED BY; Schema: public; Owner: -
--

ALTER SEQUENCE public.console1984_sessions_id_seq OWNED BY public.console1984_sessions.id;

--
-- Name: console1984_users; Type: TABLE; Schema: public; Owner: -
--

CREATE TABLE public.console1984_users (
    id bigint NOT NULL,
    username character varying NOT NULL,
    created_at timestamp(6) without time zone NOT NULL,
    updated_at timestamp(6) without time zone NOT NULL
);

--
-- Name: console1984_users_id_seq; Type: SEQUENCE; Schema: public; Owner: -
--

CREATE SEQUENCE public.console1984_users_id_seq
    START WITH 1
    INCREMENT BY 1
    NO MINVALUE
    NO MAXVALUE
    CACHE 1;

--
-- Name: console1984_users_id_seq; Type: SEQUENCE OWNED BY; Schema: public; Owner: -
--

ALTER SEQUENCE public.console1984_users_id_seq OWNED BY public.console1984_users.id;

--
-- Name: document_generation_events; Type: TABLE; Schema: public; Owner: -
--

CREATE TABLE public.document_generation_events (
    id bigint NOT NULL,
    submitter_id bigint NOT NULL,
    event_name character varying NOT NULL,
    created_at timestamp(6) without time zone NOT NULL,
    updated_at timestamp(6) without time zone NOT NULL
);

--
-- Name: document_generation_events_id_seq; Type: SEQUENCE; Schema: public; Owner: -
--

CREATE SEQUENCE public.document_generation_events_id_seq
    START WITH 1
    INCREMENT BY 1
    NO MINVALUE
    NO MAXVALUE
    CACHE 1;

--
-- Name: document_generation_events_id_seq; Type: SEQUENCE OWNED BY; Schema: public; Owner: -
--

ALTER SEQUENCE public.document_generation_events_id_seq OWNED BY public.document_generation_events.id;

--
-- Name: document_metadata; Type: TABLE; Schema: public; Owner: -
--

CREATE TABLE public.document_metadata (
    id bigint NOT NULL,
    account_id bigint NOT NULL,
    blob_checksum character varying NOT NULL,
    text_runs text NOT NULL,
    created_at timestamp(6) without time zone NOT NULL
);

--
-- Name: document_metadata_id_seq; Type: SEQUENCE; Schema: public; Owner: -
--

CREATE SEQUENCE public.document_metadata_id_seq
    START WITH 1
    INCREMENT BY 1
    NO MINVALUE
    NO MAXVALUE
    CACHE 1;

--
-- Name: document_metadata_id_seq; Type: SEQUENCE OWNED BY; Schema: public; Owner: -
--

ALTER SEQUENCE public.document_metadata_id_seq OWNED BY public.document_metadata.id;

--
-- Name: dynamic_document_versions; Type: TABLE; Schema: public; Owner: -
--

CREATE TABLE public.dynamic_document_versions (
    id bigint NOT NULL,
    dynamic_document_id bigint NOT NULL,
    sha1 character varying NOT NULL,
    areas text NOT NULL,
    created_at timestamp(6) without time zone NOT NULL,
    updated_at timestamp(6) without time zone NOT NULL
);

--
-- Name: dynamic_document_versions_id_seq; Type: SEQUENCE; Schema: public; Owner: -
--

CREATE SEQUENCE public.dynamic_document_versions_id_seq
    START WITH 1
    INCREMENT BY 1
    NO MINVALUE
    NO MAXVALUE
    CACHE 1;

--
-- Name: dynamic_document_versions_id_seq; Type: SEQUENCE OWNED BY; Schema: public; Owner: -
--

ALTER SEQUENCE public.dynamic_document_versions_id_seq OWNED BY public.dynamic_document_versions.id;

--
-- Name: dynamic_documents; Type: TABLE; Schema: public; Owner: -
--

CREATE TABLE public.dynamic_documents (
    id bigint NOT NULL,
    uuid character varying NOT NULL,
    template_id bigint NOT NULL,
    body text NOT NULL,
    head text,
    sha1 character varying NOT NULL,
    created_at timestamp(6) without time zone NOT NULL,
    updated_at timestamp(6) without time zone NOT NULL
);

--
-- Name: dynamic_documents_id_seq; Type: SEQUENCE; Schema: public; Owner: -
--

CREATE SEQUENCE public.dynamic_documents_id_seq
    START WITH 1
    INCREMENT BY 1
    NO MINVALUE
    NO MAXVALUE
    CACHE 1;

--
-- Name: dynamic_documents_id_seq; Type: SEQUENCE OWNED BY; Schema: public; Owner: -
--

ALTER SEQUENCE public.dynamic_documents_id_seq OWNED BY public.dynamic_documents.id;

--
-- Name: email_events; Type: TABLE; Schema: public; Owner: -
--

CREATE TABLE public.email_events (
    id bigint NOT NULL,
    account_id bigint NOT NULL,
    emailable_type character varying NOT NULL,
    emailable_id bigint NOT NULL,
    message_id character varying NOT NULL,
    tag character varying NOT NULL,
    event_type character varying NOT NULL,
    email character varying NOT NULL,
    data text NOT NULL,
    event_datetime timestamp(6) without time zone NOT NULL,
    created_at timestamp(6) without time zone NOT NULL
);

--
-- Name: email_events_id_seq; Type: SEQUENCE; Schema: public; Owner: -
--

CREATE SEQUENCE public.email_events_id_seq
    START WITH 1
    INCREMENT BY 1
    NO MINVALUE
    NO MAXVALUE
    CACHE 1;

--
-- Name: email_events_id_seq; Type: SEQUENCE OWNED BY; Schema: public; Owner: -
--

ALTER SEQUENCE public.email_events_id_seq OWNED BY public.email_events.id;

--
-- Name: email_message_assets; Type: TABLE; Schema: public; Owner: -
--

CREATE TABLE public.email_message_assets (
    id bigint NOT NULL,
    account_id bigint NOT NULL,
    data text NOT NULL,
    sha1 character varying NOT NULL,
    created_at timestamp(6) without time zone NOT NULL,
    updated_at timestamp(6) without time zone NOT NULL
);

--
-- Name: email_message_assets_id_seq; Type: SEQUENCE; Schema: public; Owner: -
--

CREATE SEQUENCE public.email_message_assets_id_seq
    START WITH 1
    INCREMENT BY 1
    NO MINVALUE
    NO MAXVALUE
    CACHE 1;

--
-- Name: email_message_assets_id_seq; Type: SEQUENCE OWNED BY; Schema: public; Owner: -
--

ALTER SEQUENCE public.email_message_assets_id_seq OWNED BY public.email_message_assets.id;

--
-- Name: email_messages; Type: TABLE; Schema: public; Owner: -
--

CREATE TABLE public.email_messages (
    id bigint NOT NULL,
    uuid character varying NOT NULL,
    author_id bigint NOT NULL,
    account_id bigint NOT NULL,
    subject text NOT NULL,
    body text NOT NULL,
    sha1 character varying NOT NULL,
    created_at timestamp(6) without time zone NOT NULL,
    updated_at timestamp(6) without time zone NOT NULL
);

--
-- Name: email_messages_id_seq; Type: SEQUENCE; Schema: public; Owner: -
--

CREATE SEQUENCE public.email_messages_id_seq
    START WITH 1
    INCREMENT BY 1
    NO MINVALUE
    NO MAXVALUE
    CACHE 1;

--
-- Name: email_messages_id_seq; Type: SEQUENCE OWNED BY; Schema: public; Owner: -
--

ALTER SEQUENCE public.email_messages_id_seq OWNED BY public.email_messages.id;

--
-- Name: encrypted_configs; Type: TABLE; Schema: public; Owner: -
--

CREATE TABLE public.encrypted_configs (
    id bigint NOT NULL,
    account_id bigint NOT NULL,
    key character varying NOT NULL,
    value text NOT NULL,
    created_at timestamp(6) without time zone NOT NULL,
    updated_at timestamp(6) without time zone NOT NULL
);

--
-- Name: encrypted_configs_id_seq; Type: SEQUENCE; Schema: public; Owner: -
--

CREATE SEQUENCE public.encrypted_configs_id_seq
    START WITH 1
    INCREMENT BY 1
    NO MINVALUE
    NO MAXVALUE
    CACHE 1;

--
-- Name: encrypted_configs_id_seq; Type: SEQUENCE OWNED BY; Schema: public; Owner: -
--

ALTER SEQUENCE public.encrypted_configs_id_seq OWNED BY public.encrypted_configs.id;

--
-- Name: encrypted_user_configs; Type: TABLE; Schema: public; Owner: -
--

CREATE TABLE public.encrypted_user_configs (
    id bigint NOT NULL,
    user_id bigint NOT NULL,
    key character varying NOT NULL,
    value text NOT NULL,
    created_at timestamp(6) without time zone NOT NULL,
    updated_at timestamp(6) without time zone NOT NULL
);

--
-- Name: encrypted_user_configs_id_seq; Type: SEQUENCE; Schema: public; Owner: -
--

CREATE SEQUENCE public.encrypted_user_configs_id_seq
    START WITH 1
    INCREMENT BY 1
    NO MINVALUE
    NO MAXVALUE
    CACHE 1;

--
-- Name: encrypted_user_configs_id_seq; Type: SEQUENCE OWNED BY; Schema: public; Owner: -
--

ALTER SEQUENCE public.encrypted_user_configs_id_seq OWNED BY public.encrypted_user_configs.id;

--
-- Name: lock_events; Type: TABLE; Schema: public; Owner: -
--

CREATE TABLE public.lock_events (
    id bigint NOT NULL,
    key character varying NOT NULL,
    event_name character varying NOT NULL,
    created_at timestamp(6) without time zone NOT NULL,
    updated_at timestamp(6) without time zone NOT NULL
);

--
-- Name: lock_events_id_seq; Type: SEQUENCE; Schema: public; Owner: -
--

CREATE SEQUENCE public.lock_events_id_seq
    START WITH 1
    INCREMENT BY 1
    NO MINVALUE
    NO MAXVALUE
    CACHE 1;

--
-- Name: lock_events_id_seq; Type: SEQUENCE OWNED BY; Schema: public; Owner: -
--

ALTER SEQUENCE public.lock_events_id_seq OWNED BY public.lock_events.id;

--
-- Name: mcp_tokens; Type: TABLE; Schema: public; Owner: -
--

CREATE TABLE public.mcp_tokens (
    id bigint NOT NULL,
    user_id bigint NOT NULL,
    name character varying NOT NULL,
    sha256 character varying NOT NULL,
    token_prefix character varying NOT NULL,
    archived_at timestamp(6) without time zone,
    created_at timestamp(6) without time zone NOT NULL,
    updated_at timestamp(6) without time zone NOT NULL
);

--
-- Name: mcp_tokens_id_seq; Type: SEQUENCE; Schema: public; Owner: -
--

CREATE SEQUENCE public.mcp_tokens_id_seq
    START WITH 1
    INCREMENT BY 1
    NO MINVALUE
    NO MAXVALUE
    CACHE 1;

--
-- Name: mcp_tokens_id_seq; Type: SEQUENCE OWNED BY; Schema: public; Owner: -
--

ALTER SEQUENCE public.mcp_tokens_id_seq OWNED BY public.mcp_tokens.id;

--
-- Name: oauth_access_grants; Type: TABLE; Schema: public; Owner: -
--

CREATE TABLE public.oauth_access_grants (
    id bigint NOT NULL,
    resource_owner_id bigint NOT NULL,
    application_id bigint NOT NULL,
    token character varying NOT NULL,
    expires_in integer NOT NULL,
    redirect_uri text NOT NULL,
    scopes character varying DEFAULT ''::character varying NOT NULL,
    created_at timestamp(6) without time zone NOT NULL,
    revoked_at timestamp(6) without time zone,
    code_challenge character varying,
    code_challenge_method character varying
);

--
-- Name: oauth_access_grants_id_seq; Type: SEQUENCE; Schema: public; Owner: -
--

CREATE SEQUENCE public.oauth_access_grants_id_seq
    START WITH 1
    INCREMENT BY 1
    NO MINVALUE
    NO MAXVALUE
    CACHE 1;

--
-- Name: oauth_access_grants_id_seq; Type: SEQUENCE OWNED BY; Schema: public; Owner: -
--

ALTER SEQUENCE public.oauth_access_grants_id_seq OWNED BY public.oauth_access_grants.id;

--
-- Name: oauth_access_tokens; Type: TABLE; Schema: public; Owner: -
--

CREATE TABLE public.oauth_access_tokens (
    id bigint NOT NULL,
    resource_owner_id bigint,
    application_id bigint NOT NULL,
    token character varying NOT NULL,
    refresh_token character varying,
    expires_in integer,
    scopes character varying,
    created_at timestamp(6) without time zone NOT NULL,
    revoked_at timestamp(6) without time zone,
    previous_refresh_token character varying DEFAULT ''::character varying NOT NULL
);

--
-- Name: oauth_access_tokens_id_seq; Type: SEQUENCE; Schema: public; Owner: -
--

CREATE SEQUENCE public.oauth_access_tokens_id_seq
    START WITH 1
    INCREMENT BY 1
    NO MINVALUE
    NO MAXVALUE
    CACHE 1;

--
-- Name: oauth_access_tokens_id_seq; Type: SEQUENCE OWNED BY; Schema: public; Owner: -
--

ALTER SEQUENCE public.oauth_access_tokens_id_seq OWNED BY public.oauth_access_tokens.id;

--
-- Name: oauth_applications; Type: TABLE; Schema: public; Owner: -
--

CREATE TABLE public.oauth_applications (
    id bigint NOT NULL,
    name character varying NOT NULL,
    uid character varying NOT NULL,
    secret character varying NOT NULL,
    redirect_uri text,
    scopes character varying DEFAULT ''::character varying NOT NULL,
    confidential boolean DEFAULT true NOT NULL,
    created_at timestamp(6) without time zone NOT NULL,
    updated_at timestamp(6) without time zone NOT NULL
);

--
-- Name: oauth_applications_id_seq; Type: SEQUENCE; Schema: public; Owner: -
--

CREATE SEQUENCE public.oauth_applications_id_seq
    START WITH 1
    INCREMENT BY 1
    NO MINVALUE
    NO MAXVALUE
    CACHE 1;

--
-- Name: oauth_applications_id_seq; Type: SEQUENCE OWNED BY; Schema: public; Owner: -
--

ALTER SEQUENCE public.oauth_applications_id_seq OWNED BY public.oauth_applications.id;

--
-- Name: otp_challenges; Type: TABLE; Schema: public; Owner: -
--

CREATE TABLE public.otp_challenges (
    id bigint NOT NULL,
    key character varying NOT NULL,
    version integer NOT NULL,
    nonce character varying NOT NULL,
    attempts integer DEFAULT 0 NOT NULL,
    expire_at timestamp(6) without time zone NOT NULL,
    verified_at timestamp(6) without time zone,
    created_at timestamp(6) without time zone NOT NULL
);

--
-- Name: otp_challenges_id_seq; Type: SEQUENCE; Schema: public; Owner: -
--

CREATE SEQUENCE public.otp_challenges_id_seq
    START WITH 1
    INCREMENT BY 1
    NO MINVALUE
    NO MAXVALUE
    CACHE 1;

--
-- Name: otp_challenges_id_seq; Type: SEQUENCE OWNED BY; Schema: public; Owner: -
--

ALTER SEQUENCE public.otp_challenges_id_seq OWNED BY public.otp_challenges.id;

--
-- Name: schema_migrations; Type: TABLE; Schema: public; Owner: -
--

CREATE TABLE public.schema_migrations (
    version character varying NOT NULL
);

--
-- Name: search_entries; Type: TABLE; Schema: public; Owner: -
--

CREATE TABLE public.search_entries (
    id bigint NOT NULL,
    record_type character varying NOT NULL,
    record_id bigint NOT NULL,
    account_id bigint NOT NULL,
    tsvector tsvector NOT NULL,
    created_at timestamp(6) without time zone NOT NULL,
    updated_at timestamp(6) without time zone NOT NULL,
    ngram tsvector
);

--
-- Name: search_entries_id_seq; Type: SEQUENCE; Schema: public; Owner: -
--

CREATE SEQUENCE public.search_entries_id_seq
    START WITH 1
    INCREMENT BY 1
    NO MINVALUE
    NO MAXVALUE
    CACHE 1;

--
-- Name: search_entries_id_seq; Type: SEQUENCE OWNED BY; Schema: public; Owner: -
--

ALTER SEQUENCE public.search_entries_id_seq OWNED BY public.search_entries.id;

--
-- Name: submission_events; Type: TABLE; Schema: public; Owner: -
--

CREATE TABLE public.submission_events (
    id bigint NOT NULL,
    submission_id bigint NOT NULL,
    submitter_id bigint,
    data text NOT NULL,
    event_type character varying NOT NULL,
    event_timestamp timestamp(6) without time zone NOT NULL,
    created_at timestamp(6) without time zone NOT NULL,
    updated_at timestamp(6) without time zone NOT NULL,
    account_id bigint
);

--
-- Name: submission_events_id_seq; Type: SEQUENCE; Schema: public; Owner: -
--

CREATE SEQUENCE public.submission_events_id_seq
    START WITH 1
    INCREMENT BY 1
    NO MINVALUE
    NO MAXVALUE
    CACHE 1;

--
-- Name: submission_events_id_seq; Type: SEQUENCE OWNED BY; Schema: public; Owner: -
--

ALTER SEQUENCE public.submission_events_id_seq OWNED BY public.submission_events.id;

--
-- Name: submissions; Type: TABLE; Schema: public; Owner: -
--

CREATE TABLE public.submissions (
    id bigint NOT NULL,
    template_id bigint,
    created_by_user_id bigint,
    archived_at timestamp(6) without time zone,
    created_at timestamp(6) without time zone NOT NULL,
    updated_at timestamp(6) without time zone NOT NULL,
    template_fields text,
    template_schema text,
    template_submitters text,
    source character varying NOT NULL,
    submitters_order character varying NOT NULL,
    slug character varying NOT NULL,
    preferences text NOT NULL,
    account_id bigint NOT NULL,
    expire_at timestamp(6) without time zone,
    name text,
    variables_schema text,
    variables text,
    completed_at timestamp(6) without time zone
);

--
-- Name: submissions_id_seq; Type: SEQUENCE; Schema: public; Owner: -
--

CREATE SEQUENCE public.submissions_id_seq
    START WITH 1
    INCREMENT BY 1
    NO MINVALUE
    NO MAXVALUE
    CACHE 1;

--
-- Name: submissions_id_seq; Type: SEQUENCE OWNED BY; Schema: public; Owner: -
--

ALTER SEQUENCE public.submissions_id_seq OWNED BY public.submissions.id;

--
-- Name: submitter_versions; Type: TABLE; Schema: public; Owner: -
--

CREATE TABLE public.submitter_versions (
    id bigint NOT NULL,
    submitter_id bigint NOT NULL,
    slug character varying NOT NULL,
    email character varying,
    name character varying,
    phone character varying,
    created_at timestamp(6) without time zone NOT NULL,
    updated_at timestamp(6) without time zone NOT NULL
);

--
-- Name: submitter_versions_id_seq; Type: SEQUENCE; Schema: public; Owner: -
--

CREATE SEQUENCE public.submitter_versions_id_seq
    START WITH 1
    INCREMENT BY 1
    NO MINVALUE
    NO MAXVALUE
    CACHE 1;

--
-- Name: submitter_versions_id_seq; Type: SEQUENCE OWNED BY; Schema: public; Owner: -
--

ALTER SEQUENCE public.submitter_versions_id_seq OWNED BY public.submitter_versions.id;

--
-- Name: submitters; Type: TABLE; Schema: public; Owner: -
--

CREATE TABLE public.submitters (
    id bigint NOT NULL,
    submission_id bigint NOT NULL,
    uuid character varying NOT NULL,
    email character varying,
    slug character varying NOT NULL,
    "values" text NOT NULL,
    ua character varying,
    ip character varying,
    sent_at timestamp(6) without time zone,
    opened_at timestamp(6) without time zone,
    completed_at timestamp(6) without time zone,
    created_at timestamp(6) without time zone NOT NULL,
    updated_at timestamp(6) without time zone NOT NULL,
    name character varying,
    phone character varying,
    external_id character varying,
    preferences text NOT NULL,
    metadata text NOT NULL,
    account_id bigint NOT NULL,
    declined_at timestamp(6) without time zone,
    timezone character varying,
    template_id bigint
);

--
-- Name: submitters_id_seq; Type: SEQUENCE; Schema: public; Owner: -
--

CREATE SEQUENCE public.submitters_id_seq
    START WITH 1
    INCREMENT BY 1
    NO MINVALUE
    NO MAXVALUE
    CACHE 1;

--
-- Name: submitters_id_seq; Type: SEQUENCE OWNED BY; Schema: public; Owner: -
--

ALTER SEQUENCE public.submitters_id_seq OWNED BY public.submitters.id;

--
-- Name: template_accesses; Type: TABLE; Schema: public; Owner: -
--

CREATE TABLE public.template_accesses (
    id bigint NOT NULL,
    template_id bigint NOT NULL,
    user_id bigint NOT NULL,
    created_at timestamp(6) without time zone NOT NULL,
    updated_at timestamp(6) without time zone NOT NULL
);

--
-- Name: template_accesses_id_seq; Type: SEQUENCE; Schema: public; Owner: -
--

CREATE SEQUENCE public.template_accesses_id_seq
    START WITH 1
    INCREMENT BY 1
    NO MINVALUE
    NO MAXVALUE
    CACHE 1;

--
-- Name: template_accesses_id_seq; Type: SEQUENCE OWNED BY; Schema: public; Owner: -
--

ALTER SEQUENCE public.template_accesses_id_seq OWNED BY public.template_accesses.id;

--
-- Name: template_folders; Type: TABLE; Schema: public; Owner: -
--

CREATE TABLE public.template_folders (
    id bigint NOT NULL,
    name character varying NOT NULL,
    author_id bigint NOT NULL,
    account_id bigint NOT NULL,
    archived_at timestamp(6) without time zone,
    created_at timestamp(6) without time zone NOT NULL,
    updated_at timestamp(6) without time zone NOT NULL,
    parent_folder_id bigint
);

--
-- Name: template_folders_id_seq; Type: SEQUENCE; Schema: public; Owner: -
--

CREATE SEQUENCE public.template_folders_id_seq
    START WITH 1
    INCREMENT BY 1
    NO MINVALUE
    NO MAXVALUE
    CACHE 1;

--
-- Name: template_folders_id_seq; Type: SEQUENCE OWNED BY; Schema: public; Owner: -
--

ALTER SEQUENCE public.template_folders_id_seq OWNED BY public.template_folders.id;

--
-- Name: template_sharings; Type: TABLE; Schema: public; Owner: -
--

CREATE TABLE public.template_sharings (
    id bigint NOT NULL,
    template_id bigint NOT NULL,
    account_id bigint NOT NULL,
    ability character varying NOT NULL,
    created_at timestamp(6) without time zone NOT NULL,
    updated_at timestamp(6) without time zone NOT NULL
);

--
-- Name: template_sharings_id_seq; Type: SEQUENCE; Schema: public; Owner: -
--

CREATE SEQUENCE public.template_sharings_id_seq
    START WITH 1
    INCREMENT BY 1
    NO MINVALUE
    NO MAXVALUE
    CACHE 1;

--
-- Name: template_sharings_id_seq; Type: SEQUENCE OWNED BY; Schema: public; Owner: -
--

ALTER SEQUENCE public.template_sharings_id_seq OWNED BY public.template_sharings.id;

--
-- Name: template_versions; Type: TABLE; Schema: public; Owner: -
--

CREATE TABLE public.template_versions (
    id bigint NOT NULL,
    template_id bigint NOT NULL,
    account_id bigint NOT NULL,
    author_id bigint NOT NULL,
    data text NOT NULL,
    sha1 character varying NOT NULL,
    created_at timestamp(6) without time zone NOT NULL,
    updated_at timestamp(6) without time zone NOT NULL
);

--
-- Name: template_versions_id_seq; Type: SEQUENCE; Schema: public; Owner: -
--

CREATE SEQUENCE public.template_versions_id_seq
    START WITH 1
    INCREMENT BY 1
    NO MINVALUE
    NO MAXVALUE
    CACHE 1;

--
-- Name: template_versions_id_seq; Type: SEQUENCE OWNED BY; Schema: public; Owner: -
--

ALTER SEQUENCE public.template_versions_id_seq OWNED BY public.template_versions.id;

--
-- Name: templates; Type: TABLE; Schema: public; Owner: -
--

CREATE TABLE public.templates (
    id bigint NOT NULL,
    slug character varying NOT NULL,
    name character varying NOT NULL,
    schema text NOT NULL,
    fields text NOT NULL,
    submitters text NOT NULL,
    author_id bigint NOT NULL,
    account_id bigint NOT NULL,
    archived_at timestamp(6) without time zone,
    created_at timestamp(6) without time zone NOT NULL,
    updated_at timestamp(6) without time zone NOT NULL,
    source text NOT NULL,
    folder_id bigint NOT NULL,
    external_id character varying,
    preferences text NOT NULL,
    shared_link boolean DEFAULT false NOT NULL,
    variables_schema text
);

--
-- Name: templates_id_seq; Type: SEQUENCE; Schema: public; Owner: -
--

CREATE SEQUENCE public.templates_id_seq
    START WITH 1
    INCREMENT BY 1
    NO MINVALUE
    NO MAXVALUE
    CACHE 1;

--
-- Name: templates_id_seq; Type: SEQUENCE OWNED BY; Schema: public; Owner: -
--

ALTER SEQUENCE public.templates_id_seq OWNED BY public.templates.id;

--
-- Name: user_configs; Type: TABLE; Schema: public; Owner: -
--

CREATE TABLE public.user_configs (
    id bigint NOT NULL,
    user_id bigint NOT NULL,
    key character varying NOT NULL,
    value text NOT NULL,
    created_at timestamp(6) without time zone NOT NULL,
    updated_at timestamp(6) without time zone NOT NULL
);

--
-- Name: user_configs_id_seq; Type: SEQUENCE; Schema: public; Owner: -
--

CREATE SEQUENCE public.user_configs_id_seq
    START WITH 1
    INCREMENT BY 1
    NO MINVALUE
    NO MAXVALUE
    CACHE 1;

--
-- Name: user_configs_id_seq; Type: SEQUENCE OWNED BY; Schema: public; Owner: -
--

ALTER SEQUENCE public.user_configs_id_seq OWNED BY public.user_configs.id;

--
-- Name: users; Type: TABLE; Schema: public; Owner: -
--

CREATE TABLE public.users (
    id bigint NOT NULL,
    first_name character varying,
    last_name character varying,
    email character varying NOT NULL,
    role character varying NOT NULL,
    encrypted_password character varying NOT NULL,
    account_id bigint NOT NULL,
    reset_password_token character varying,
    reset_password_sent_at timestamp(6) without time zone,
    remember_created_at timestamp(6) without time zone,
    sign_in_count integer DEFAULT 0 NOT NULL,
    current_sign_in_at timestamp(6) without time zone,
    last_sign_in_at timestamp(6) without time zone,
    current_sign_in_ip character varying,
    last_sign_in_ip character varying,
    failed_attempts integer DEFAULT 0 NOT NULL,
    unlock_token character varying,
    locked_at timestamp(6) without time zone,
    archived_at timestamp(6) without time zone,
    created_at timestamp(6) without time zone NOT NULL,
    updated_at timestamp(6) without time zone NOT NULL,
    uuid character varying NOT NULL,
    otp_secret character varying,
    consumed_timestep integer,
    otp_required_for_login boolean DEFAULT false NOT NULL,
    confirmation_token character varying,
    confirmed_at timestamp(6) without time zone,
    confirmation_sent_at timestamp(6) without time zone,
    unconfirmed_email character varying
);

--
-- Name: users_id_seq; Type: SEQUENCE; Schema: public; Owner: -
--

CREATE SEQUENCE public.users_id_seq
    START WITH 1
    INCREMENT BY 1
    NO MINVALUE
    NO MAXVALUE
    CACHE 1;

--
-- Name: users_id_seq; Type: SEQUENCE OWNED BY; Schema: public; Owner: -
--

ALTER SEQUENCE public.users_id_seq OWNED BY public.users.id;

--
-- Name: webhook_attempts; Type: TABLE; Schema: public; Owner: -
--

CREATE TABLE public.webhook_attempts (
    id bigint NOT NULL,
    webhook_event_id bigint NOT NULL,
    response_body text,
    response_status_code integer NOT NULL,
    attempt integer NOT NULL,
    created_at timestamp(6) without time zone NOT NULL,
    updated_at timestamp(6) without time zone NOT NULL
);

--
-- Name: webhook_attempts_id_seq; Type: SEQUENCE; Schema: public; Owner: -
--

CREATE SEQUENCE public.webhook_attempts_id_seq
    START WITH 1
    INCREMENT BY 1
    NO MINVALUE
    NO MAXVALUE
    CACHE 1;

--
-- Name: webhook_attempts_id_seq; Type: SEQUENCE OWNED BY; Schema: public; Owner: -
--

ALTER SEQUENCE public.webhook_attempts_id_seq OWNED BY public.webhook_attempts.id;

--
-- Name: webhook_events; Type: TABLE; Schema: public; Owner: -
--

CREATE TABLE public.webhook_events (
    id bigint NOT NULL,
    uuid character varying NOT NULL,
    webhook_url_id bigint NOT NULL,
    account_id bigint NOT NULL,
    record_id bigint NOT NULL,
    record_type character varying NOT NULL,
    event_type character varying NOT NULL,
    status character varying NOT NULL,
    created_at timestamp(6) without time zone NOT NULL,
    updated_at timestamp(6) without time zone NOT NULL
);

--
-- Name: webhook_events_id_seq; Type: SEQUENCE; Schema: public; Owner: -
--

CREATE SEQUENCE public.webhook_events_id_seq
    START WITH 1
    INCREMENT BY 1
    NO MINVALUE
    NO MAXVALUE
    CACHE 1;

--
-- Name: webhook_events_id_seq; Type: SEQUENCE OWNED BY; Schema: public; Owner: -
--

ALTER SEQUENCE public.webhook_events_id_seq OWNED BY public.webhook_events.id;

--
-- Name: webhook_urls; Type: TABLE; Schema: public; Owner: -
--

CREATE TABLE public.webhook_urls (
    id bigint NOT NULL,
    account_id bigint NOT NULL,
    url text NOT NULL,
    events text NOT NULL,
    sha1 character varying NOT NULL,
    created_at timestamp(6) without time zone NOT NULL,
    updated_at timestamp(6) without time zone NOT NULL,
    secret text NOT NULL,
    hmac_secret text NOT NULL
);

--
-- Name: webhook_urls_id_seq; Type: SEQUENCE; Schema: public; Owner: -
--

CREATE SEQUENCE public.webhook_urls_id_seq
    START WITH 1
    INCREMENT BY 1
    NO MINVALUE
    NO MAXVALUE
    CACHE 1;

--
-- Name: webhook_urls_id_seq; Type: SEQUENCE OWNED BY; Schema: public; Owner: -
--

ALTER SEQUENCE public.webhook_urls_id_seq OWNED BY public.webhook_urls.id;

--
-- Name: access_tokens id; Type: DEFAULT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.access_tokens ALTER COLUMN id SET DEFAULT nextval('public.access_tokens_id_seq'::regclass);

--
-- Name: account_accesses id; Type: DEFAULT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.account_accesses ALTER COLUMN id SET DEFAULT nextval('public.account_accesses_id_seq'::regclass);

--
-- Name: account_configs id; Type: DEFAULT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.account_configs ALTER COLUMN id SET DEFAULT nextval('public.account_configs_id_seq'::regclass);

--
-- Name: account_linked_accounts id; Type: DEFAULT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.account_linked_accounts ALTER COLUMN id SET DEFAULT nextval('public.account_linked_accounts_id_seq'::regclass);

--
-- Name: accounts id; Type: DEFAULT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.accounts ALTER COLUMN id SET DEFAULT nextval('public.accounts_id_seq'::regclass);

--
-- Name: active_storage_attachments id; Type: DEFAULT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.active_storage_attachments ALTER COLUMN id SET DEFAULT nextval('public.active_storage_attachments_id_seq'::regclass);

--
-- Name: active_storage_blobs id; Type: DEFAULT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.active_storage_blobs ALTER COLUMN id SET DEFAULT nextval('public.active_storage_blobs_id_seq'::regclass);

--
-- Name: active_storage_variant_records id; Type: DEFAULT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.active_storage_variant_records ALTER COLUMN id SET DEFAULT nextval('public.active_storage_variant_records_id_seq'::regclass);

--
-- Name: completed_documents id; Type: DEFAULT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.completed_documents ALTER COLUMN id SET DEFAULT nextval('public.completed_documents_id_seq'::regclass);

--
-- Name: completed_submitters id; Type: DEFAULT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.completed_submitters ALTER COLUMN id SET DEFAULT nextval('public.completed_submitters_id_seq'::regclass);

--
-- Name: console1984_commands id; Type: DEFAULT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.console1984_commands ALTER COLUMN id SET DEFAULT nextval('public.console1984_commands_id_seq'::regclass);

--
-- Name: console1984_sensitive_accesses id; Type: DEFAULT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.console1984_sensitive_accesses ALTER COLUMN id SET DEFAULT nextval('public.console1984_sensitive_accesses_id_seq'::regclass);

--
-- Name: console1984_sessions id; Type: DEFAULT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.console1984_sessions ALTER COLUMN id SET DEFAULT nextval('public.console1984_sessions_id_seq'::regclass);

--
-- Name: console1984_users id; Type: DEFAULT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.console1984_users ALTER COLUMN id SET DEFAULT nextval('public.console1984_users_id_seq'::regclass);

--
-- Name: document_generation_events id; Type: DEFAULT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.document_generation_events ALTER COLUMN id SET DEFAULT nextval('public.document_generation_events_id_seq'::regclass);

--
-- Name: document_metadata id; Type: DEFAULT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.document_metadata ALTER COLUMN id SET DEFAULT nextval('public.document_metadata_id_seq'::regclass);

--
-- Name: dynamic_document_versions id; Type: DEFAULT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.dynamic_document_versions ALTER COLUMN id SET DEFAULT nextval('public.dynamic_document_versions_id_seq'::regclass);

--
-- Name: dynamic_documents id; Type: DEFAULT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.dynamic_documents ALTER COLUMN id SET DEFAULT nextval('public.dynamic_documents_id_seq'::regclass);

--
-- Name: email_events id; Type: DEFAULT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.email_events ALTER COLUMN id SET DEFAULT nextval('public.email_events_id_seq'::regclass);

--
-- Name: email_message_assets id; Type: DEFAULT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.email_message_assets ALTER COLUMN id SET DEFAULT nextval('public.email_message_assets_id_seq'::regclass);

--
-- Name: email_messages id; Type: DEFAULT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.email_messages ALTER COLUMN id SET DEFAULT nextval('public.email_messages_id_seq'::regclass);

--
-- Name: encrypted_configs id; Type: DEFAULT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.encrypted_configs ALTER COLUMN id SET DEFAULT nextval('public.encrypted_configs_id_seq'::regclass);

--
-- Name: encrypted_user_configs id; Type: DEFAULT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.encrypted_user_configs ALTER COLUMN id SET DEFAULT nextval('public.encrypted_user_configs_id_seq'::regclass);

--
-- Name: lock_events id; Type: DEFAULT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.lock_events ALTER COLUMN id SET DEFAULT nextval('public.lock_events_id_seq'::regclass);

--
-- Name: mcp_tokens id; Type: DEFAULT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.mcp_tokens ALTER COLUMN id SET DEFAULT nextval('public.mcp_tokens_id_seq'::regclass);

--
-- Name: oauth_access_grants id; Type: DEFAULT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.oauth_access_grants ALTER COLUMN id SET DEFAULT nextval('public.oauth_access_grants_id_seq'::regclass);

--
-- Name: oauth_access_tokens id; Type: DEFAULT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.oauth_access_tokens ALTER COLUMN id SET DEFAULT nextval('public.oauth_access_tokens_id_seq'::regclass);

--
-- Name: oauth_applications id; Type: DEFAULT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.oauth_applications ALTER COLUMN id SET DEFAULT nextval('public.oauth_applications_id_seq'::regclass);

--
-- Name: otp_challenges id; Type: DEFAULT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.otp_challenges ALTER COLUMN id SET DEFAULT nextval('public.otp_challenges_id_seq'::regclass);

--
-- Name: search_entries id; Type: DEFAULT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.search_entries ALTER COLUMN id SET DEFAULT nextval('public.search_entries_id_seq'::regclass);

--
-- Name: submission_events id; Type: DEFAULT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.submission_events ALTER COLUMN id SET DEFAULT nextval('public.submission_events_id_seq'::regclass);

--
-- Name: submissions id; Type: DEFAULT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.submissions ALTER COLUMN id SET DEFAULT nextval('public.submissions_id_seq'::regclass);

--
-- Name: submitter_versions id; Type: DEFAULT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.submitter_versions ALTER COLUMN id SET DEFAULT nextval('public.submitter_versions_id_seq'::regclass);

--
-- Name: submitters id; Type: DEFAULT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.submitters ALTER COLUMN id SET DEFAULT nextval('public.submitters_id_seq'::regclass);

--
-- Name: template_accesses id; Type: DEFAULT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.template_accesses ALTER COLUMN id SET DEFAULT nextval('public.template_accesses_id_seq'::regclass);

--
-- Name: template_folders id; Type: DEFAULT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.template_folders ALTER COLUMN id SET DEFAULT nextval('public.template_folders_id_seq'::regclass);

--
-- Name: template_sharings id; Type: DEFAULT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.template_sharings ALTER COLUMN id SET DEFAULT nextval('public.template_sharings_id_seq'::regclass);

--
-- Name: template_versions id; Type: DEFAULT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.template_versions ALTER COLUMN id SET DEFAULT nextval('public.template_versions_id_seq'::regclass);

--
-- Name: templates id; Type: DEFAULT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.templates ALTER COLUMN id SET DEFAULT nextval('public.templates_id_seq'::regclass);

--
-- Name: user_configs id; Type: DEFAULT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.user_configs ALTER COLUMN id SET DEFAULT nextval('public.user_configs_id_seq'::regclass);

--
-- Name: users id; Type: DEFAULT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.users ALTER COLUMN id SET DEFAULT nextval('public.users_id_seq'::regclass);

--
-- Name: webhook_attempts id; Type: DEFAULT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.webhook_attempts ALTER COLUMN id SET DEFAULT nextval('public.webhook_attempts_id_seq'::regclass);

--
-- Name: webhook_events id; Type: DEFAULT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.webhook_events ALTER COLUMN id SET DEFAULT nextval('public.webhook_events_id_seq'::regclass);

--
-- Name: webhook_urls id; Type: DEFAULT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.webhook_urls ALTER COLUMN id SET DEFAULT nextval('public.webhook_urls_id_seq'::regclass);

--
-- Name: access_tokens access_tokens_pkey; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.access_tokens
    ADD CONSTRAINT access_tokens_pkey PRIMARY KEY (id);

--
-- Name: account_accesses account_accesses_pkey; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.account_accesses
    ADD CONSTRAINT account_accesses_pkey PRIMARY KEY (id);

--
-- Name: account_configs account_configs_pkey; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.account_configs
    ADD CONSTRAINT account_configs_pkey PRIMARY KEY (id);

--
-- Name: account_linked_accounts account_linked_accounts_pkey; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.account_linked_accounts
    ADD CONSTRAINT account_linked_accounts_pkey PRIMARY KEY (id);

--
-- Name: accounts accounts_pkey; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.accounts
    ADD CONSTRAINT accounts_pkey PRIMARY KEY (id);

--
-- Name: active_storage_attachments active_storage_attachments_pkey; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.active_storage_attachments
    ADD CONSTRAINT active_storage_attachments_pkey PRIMARY KEY (id);

--
-- Name: active_storage_blobs active_storage_blobs_pkey; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.active_storage_blobs
    ADD CONSTRAINT active_storage_blobs_pkey PRIMARY KEY (id);

--
-- Name: active_storage_variant_records active_storage_variant_records_pkey; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.active_storage_variant_records
    ADD CONSTRAINT active_storage_variant_records_pkey PRIMARY KEY (id);

--
-- Name: ar_internal_metadata ar_internal_metadata_pkey; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.ar_internal_metadata
    ADD CONSTRAINT ar_internal_metadata_pkey PRIMARY KEY (key);

--
-- Name: completed_documents completed_documents_pkey; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.completed_documents
    ADD CONSTRAINT completed_documents_pkey PRIMARY KEY (id);

--
-- Name: completed_submitters completed_submitters_pkey; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.completed_submitters
    ADD CONSTRAINT completed_submitters_pkey PRIMARY KEY (id);

--
-- Name: console1984_commands console1984_commands_pkey; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.console1984_commands
    ADD CONSTRAINT console1984_commands_pkey PRIMARY KEY (id);

--
-- Name: console1984_sensitive_accesses console1984_sensitive_accesses_pkey; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.console1984_sensitive_accesses
    ADD CONSTRAINT console1984_sensitive_accesses_pkey PRIMARY KEY (id);

--
-- Name: console1984_sessions console1984_sessions_pkey; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.console1984_sessions
    ADD CONSTRAINT console1984_sessions_pkey PRIMARY KEY (id);

--
-- Name: console1984_users console1984_users_pkey; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.console1984_users
    ADD CONSTRAINT console1984_users_pkey PRIMARY KEY (id);

--
-- Name: document_generation_events document_generation_events_pkey; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.document_generation_events
    ADD CONSTRAINT document_generation_events_pkey PRIMARY KEY (id);

--
-- Name: document_metadata document_metadata_pkey; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.document_metadata
    ADD CONSTRAINT document_metadata_pkey PRIMARY KEY (id);

--
-- Name: dynamic_document_versions dynamic_document_versions_pkey; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.dynamic_document_versions
    ADD CONSTRAINT dynamic_document_versions_pkey PRIMARY KEY (id);

--
-- Name: dynamic_documents dynamic_documents_pkey; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.dynamic_documents
    ADD CONSTRAINT dynamic_documents_pkey PRIMARY KEY (id);

--
-- Name: email_events email_events_pkey; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.email_events
    ADD CONSTRAINT email_events_pkey PRIMARY KEY (id);

--
-- Name: email_message_assets email_message_assets_pkey; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.email_message_assets
    ADD CONSTRAINT email_message_assets_pkey PRIMARY KEY (id);

--
-- Name: email_messages email_messages_pkey; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.email_messages
    ADD CONSTRAINT email_messages_pkey PRIMARY KEY (id);

--
-- Name: encrypted_configs encrypted_configs_pkey; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.encrypted_configs
    ADD CONSTRAINT encrypted_configs_pkey PRIMARY KEY (id);

--
-- Name: encrypted_user_configs encrypted_user_configs_pkey; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.encrypted_user_configs
    ADD CONSTRAINT encrypted_user_configs_pkey PRIMARY KEY (id);

--
-- Name: lock_events lock_events_pkey; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.lock_events
    ADD CONSTRAINT lock_events_pkey PRIMARY KEY (id);

--
-- Name: mcp_tokens mcp_tokens_pkey; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.mcp_tokens
    ADD CONSTRAINT mcp_tokens_pkey PRIMARY KEY (id);

--
-- Name: oauth_access_grants oauth_access_grants_pkey; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.oauth_access_grants
    ADD CONSTRAINT oauth_access_grants_pkey PRIMARY KEY (id);

--
-- Name: oauth_access_tokens oauth_access_tokens_pkey; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.oauth_access_tokens
    ADD CONSTRAINT oauth_access_tokens_pkey PRIMARY KEY (id);

--
-- Name: oauth_applications oauth_applications_pkey; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.oauth_applications
    ADD CONSTRAINT oauth_applications_pkey PRIMARY KEY (id);

--
-- Name: otp_challenges otp_challenges_pkey; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.otp_challenges
    ADD CONSTRAINT otp_challenges_pkey PRIMARY KEY (id);

--
-- Name: schema_migrations schema_migrations_pkey; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.schema_migrations
    ADD CONSTRAINT schema_migrations_pkey PRIMARY KEY (version);

--
-- Name: search_entries search_entries_pkey; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.search_entries
    ADD CONSTRAINT search_entries_pkey PRIMARY KEY (id);

--
-- Name: submission_events submission_events_pkey; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.submission_events
    ADD CONSTRAINT submission_events_pkey PRIMARY KEY (id);

--
-- Name: submissions submissions_pkey; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.submissions
    ADD CONSTRAINT submissions_pkey PRIMARY KEY (id);

--
-- Name: submitter_versions submitter_versions_pkey; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.submitter_versions
    ADD CONSTRAINT submitter_versions_pkey PRIMARY KEY (id);

--
-- Name: submitters submitters_pkey; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.submitters
    ADD CONSTRAINT submitters_pkey PRIMARY KEY (id);

--
-- Name: template_accesses template_accesses_pkey; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.template_accesses
    ADD CONSTRAINT template_accesses_pkey PRIMARY KEY (id);

--
-- Name: template_folders template_folders_pkey; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.template_folders
    ADD CONSTRAINT template_folders_pkey PRIMARY KEY (id);

--
-- Name: template_sharings template_sharings_pkey; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.template_sharings
    ADD CONSTRAINT template_sharings_pkey PRIMARY KEY (id);

--
-- Name: template_versions template_versions_pkey; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.template_versions
    ADD CONSTRAINT template_versions_pkey PRIMARY KEY (id);

--
-- Name: templates templates_pkey; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.templates
    ADD CONSTRAINT templates_pkey PRIMARY KEY (id);

--
-- Name: user_configs user_configs_pkey; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.user_configs
    ADD CONSTRAINT user_configs_pkey PRIMARY KEY (id);

--
-- Name: users users_pkey; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.users
    ADD CONSTRAINT users_pkey PRIMARY KEY (id);

--
-- Name: webhook_attempts webhook_attempts_pkey; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.webhook_attempts
    ADD CONSTRAINT webhook_attempts_pkey PRIMARY KEY (id);

--
-- Name: webhook_events webhook_events_pkey; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.webhook_events
    ADD CONSTRAINT webhook_events_pkey PRIMARY KEY (id);

--
-- Name: webhook_urls webhook_urls_pkey; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.webhook_urls
    ADD CONSTRAINT webhook_urls_pkey PRIMARY KEY (id);

--
-- Name: idx_on_account_id_linked_account_id_48ab9f79d2; Type: INDEX; Schema: public; Owner: -
--

CREATE UNIQUE INDEX idx_on_account_id_linked_account_id_48ab9f79d2 ON public.account_linked_accounts USING btree (account_id, linked_account_id);

--
-- Name: idx_on_dynamic_document_id_sha1_3503adf557; Type: INDEX; Schema: public; Owner: -
--

CREATE UNIQUE INDEX idx_on_dynamic_document_id_sha1_3503adf557 ON public.dynamic_document_versions USING btree (dynamic_document_id, sha1);

--
-- Name: idx_on_record_type_record_id_name_blob_id_0be5805727; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX idx_on_record_type_record_id_name_blob_id_0be5805727 ON public.active_storage_attachments USING btree (record_type, record_id, name, blob_id);

--
-- Name: index_access_tokens_on_sha256; Type: INDEX; Schema: public; Owner: -
--

CREATE UNIQUE INDEX index_access_tokens_on_sha256 ON public.access_tokens USING btree (sha256);

--
-- Name: index_access_tokens_on_user_id; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX index_access_tokens_on_user_id ON public.access_tokens USING btree (user_id);

--
-- Name: index_account_accesses_on_account_id_and_user_id; Type: INDEX; Schema: public; Owner: -
--

CREATE UNIQUE INDEX index_account_accesses_on_account_id_and_user_id ON public.account_accesses USING btree (account_id, user_id);

--
-- Name: index_account_configs_on_account_id; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX index_account_configs_on_account_id ON public.account_configs USING btree (account_id);

--
-- Name: index_account_configs_on_account_id_and_key; Type: INDEX; Schema: public; Owner: -
--

CREATE UNIQUE INDEX index_account_configs_on_account_id_and_key ON public.account_configs USING btree (account_id, key);

--
-- Name: index_account_linked_accounts_on_account_id; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX index_account_linked_accounts_on_account_id ON public.account_linked_accounts USING btree (account_id);

--
-- Name: index_account_linked_accounts_on_linked_account_id; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX index_account_linked_accounts_on_linked_account_id ON public.account_linked_accounts USING btree (linked_account_id);

--
-- Name: index_accounts_on_uuid; Type: INDEX; Schema: public; Owner: -
--

CREATE UNIQUE INDEX index_accounts_on_uuid ON public.accounts USING btree (uuid);

--
-- Name: index_active_storage_attachments_on_blob_id; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX index_active_storage_attachments_on_blob_id ON public.active_storage_attachments USING btree (blob_id);

--
-- Name: index_active_storage_attachments_on_uuid; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX index_active_storage_attachments_on_uuid ON public.active_storage_attachments USING btree (uuid);

--
-- Name: index_active_storage_blobs_on_checksum; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX index_active_storage_blobs_on_checksum ON public.active_storage_blobs USING btree (checksum);

--
-- Name: index_active_storage_blobs_on_key; Type: INDEX; Schema: public; Owner: -
--

CREATE UNIQUE INDEX index_active_storage_blobs_on_key ON public.active_storage_blobs USING btree (key);

--
-- Name: index_active_storage_blobs_on_uuid; Type: INDEX; Schema: public; Owner: -
--

CREATE UNIQUE INDEX index_active_storage_blobs_on_uuid ON public.active_storage_blobs USING btree (uuid);

--
-- Name: index_active_storage_variant_records_uniqueness; Type: INDEX; Schema: public; Owner: -
--

CREATE UNIQUE INDEX index_active_storage_variant_records_uniqueness ON public.active_storage_variant_records USING btree (blob_id, variation_digest);

--
-- Name: index_completed_documents_on_sha256; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX index_completed_documents_on_sha256 ON public.completed_documents USING btree (sha256);

--
-- Name: index_completed_documents_on_submitter_id; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX index_completed_documents_on_submitter_id ON public.completed_documents USING btree (submitter_id);

--
-- Name: index_completed_submitters_account_id_completed_at_is_first; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX index_completed_submitters_account_id_completed_at_is_first ON public.completed_submitters USING btree (account_id, completed_at) WHERE (is_first = true);

--
-- Name: index_completed_submitters_on_account_id_and_completed_at; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX index_completed_submitters_on_account_id_and_completed_at ON public.completed_submitters USING btree (account_id, completed_at);

--
-- Name: index_completed_submitters_on_submission_id; Type: INDEX; Schema: public; Owner: -
--

CREATE UNIQUE INDEX index_completed_submitters_on_submission_id ON public.completed_submitters USING btree (submission_id) WHERE (is_first = true);

--
-- Name: index_completed_submitters_on_submitter_id; Type: INDEX; Schema: public; Owner: -
--

CREATE UNIQUE INDEX index_completed_submitters_on_submitter_id ON public.completed_submitters USING btree (submitter_id);

--
-- Name: index_console1984_commands_on_sensitive_access_id; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX index_console1984_commands_on_sensitive_access_id ON public.console1984_commands USING btree (sensitive_access_id);

--
-- Name: index_console1984_sensitive_accesses_on_session_id; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX index_console1984_sensitive_accesses_on_session_id ON public.console1984_sensitive_accesses USING btree (session_id);

--
-- Name: index_console1984_sessions_on_created_at; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX index_console1984_sessions_on_created_at ON public.console1984_sessions USING btree (created_at);

--
-- Name: index_console1984_sessions_on_user_id_and_created_at; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX index_console1984_sessions_on_user_id_and_created_at ON public.console1984_sessions USING btree (user_id, created_at);

--
-- Name: index_console1984_users_on_username; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX index_console1984_users_on_username ON public.console1984_users USING btree (username);

--
-- Name: index_document_generation_events_on_submitter_id; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX index_document_generation_events_on_submitter_id ON public.document_generation_events USING btree (submitter_id);

--
-- Name: index_document_generation_events_on_submitter_id_and_event_name; Type: INDEX; Schema: public; Owner: -
--

CREATE UNIQUE INDEX index_document_generation_events_on_submitter_id_and_event_name ON public.document_generation_events USING btree (submitter_id, event_name) WHERE ((event_name)::text = ANY ((ARRAY['start'::character varying, 'complete'::character varying])::text[]));

--
-- Name: index_document_metadata_on_account_id_and_blob_checksum; Type: INDEX; Schema: public; Owner: -
--

CREATE UNIQUE INDEX index_document_metadata_on_account_id_and_blob_checksum ON public.document_metadata USING btree (account_id, blob_checksum);

--
-- Name: index_dynamic_documents_on_template_id; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX index_dynamic_documents_on_template_id ON public.dynamic_documents USING btree (template_id);

--
-- Name: index_email_events_on_account_id_and_event_datetime; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX index_email_events_on_account_id_and_event_datetime ON public.email_events USING btree (account_id, event_datetime);

--
-- Name: index_email_events_on_email; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX index_email_events_on_email ON public.email_events USING btree (email);

--
-- Name: index_email_events_on_email_event_types; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX index_email_events_on_email_event_types ON public.email_events USING btree (email) WHERE ((event_type)::text = ANY ((ARRAY['bounce'::character varying, 'soft_bounce'::character varying, 'permanent_bounce'::character varying, 'complaint'::character varying, 'soft_complaint'::character varying])::text[]));

--
-- Name: index_email_events_on_emailable; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX index_email_events_on_emailable ON public.email_events USING btree (emailable_type, emailable_id);

--
-- Name: index_email_events_on_message_id; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX index_email_events_on_message_id ON public.email_events USING btree (message_id);

--
-- Name: index_email_message_assets_on_account_id_and_sha1; Type: INDEX; Schema: public; Owner: -
--

CREATE UNIQUE INDEX index_email_message_assets_on_account_id_and_sha1 ON public.email_message_assets USING btree (account_id, sha1);

--
-- Name: index_email_messages_on_account_id; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX index_email_messages_on_account_id ON public.email_messages USING btree (account_id);

--
-- Name: index_email_messages_on_sha1; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX index_email_messages_on_sha1 ON public.email_messages USING btree (sha1);

--
-- Name: index_email_messages_on_uuid; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX index_email_messages_on_uuid ON public.email_messages USING btree (uuid);

--
-- Name: index_encrypted_configs_on_account_id; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX index_encrypted_configs_on_account_id ON public.encrypted_configs USING btree (account_id);

--
-- Name: index_encrypted_configs_on_account_id_and_key; Type: INDEX; Schema: public; Owner: -
--

CREATE UNIQUE INDEX index_encrypted_configs_on_account_id_and_key ON public.encrypted_configs USING btree (account_id, key);

--
-- Name: index_encrypted_user_configs_on_user_id; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX index_encrypted_user_configs_on_user_id ON public.encrypted_user_configs USING btree (user_id);

--
-- Name: index_encrypted_user_configs_on_user_id_and_key; Type: INDEX; Schema: public; Owner: -
--

CREATE UNIQUE INDEX index_encrypted_user_configs_on_user_id_and_key ON public.encrypted_user_configs USING btree (user_id, key);

--
-- Name: index_lock_events_on_event_name_and_key; Type: INDEX; Schema: public; Owner: -
--

CREATE UNIQUE INDEX index_lock_events_on_event_name_and_key ON public.lock_events USING btree (event_name, key) WHERE ((event_name)::text = ANY ((ARRAY['start'::character varying, 'complete'::character varying])::text[]));

--
-- Name: index_lock_events_on_key; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX index_lock_events_on_key ON public.lock_events USING btree (key);

--
-- Name: index_mcp_tokens_on_sha256; Type: INDEX; Schema: public; Owner: -
--

CREATE UNIQUE INDEX index_mcp_tokens_on_sha256 ON public.mcp_tokens USING btree (sha256);

--
-- Name: index_mcp_tokens_on_user_id; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX index_mcp_tokens_on_user_id ON public.mcp_tokens USING btree (user_id);

--
-- Name: index_oauth_access_grants_on_application_id; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX index_oauth_access_grants_on_application_id ON public.oauth_access_grants USING btree (application_id);

--
-- Name: index_oauth_access_grants_on_resource_owner_id; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX index_oauth_access_grants_on_resource_owner_id ON public.oauth_access_grants USING btree (resource_owner_id);

--
-- Name: index_oauth_access_grants_on_token; Type: INDEX; Schema: public; Owner: -
--

CREATE UNIQUE INDEX index_oauth_access_grants_on_token ON public.oauth_access_grants USING btree (token);

--
-- Name: index_oauth_access_tokens_on_application_id; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX index_oauth_access_tokens_on_application_id ON public.oauth_access_tokens USING btree (application_id);

--
-- Name: index_oauth_access_tokens_on_refresh_token; Type: INDEX; Schema: public; Owner: -
--

CREATE UNIQUE INDEX index_oauth_access_tokens_on_refresh_token ON public.oauth_access_tokens USING btree (refresh_token);

--
-- Name: index_oauth_access_tokens_on_resource_owner_id; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX index_oauth_access_tokens_on_resource_owner_id ON public.oauth_access_tokens USING btree (resource_owner_id);

--
-- Name: index_oauth_access_tokens_on_token; Type: INDEX; Schema: public; Owner: -
--

CREATE UNIQUE INDEX index_oauth_access_tokens_on_token ON public.oauth_access_tokens USING btree (token);

--
-- Name: index_oauth_applications_on_uid; Type: INDEX; Schema: public; Owner: -
--

CREATE UNIQUE INDEX index_oauth_applications_on_uid ON public.oauth_applications USING btree (uid);

--
-- Name: index_otp_challenges_on_key_and_version; Type: INDEX; Schema: public; Owner: -
--

CREATE UNIQUE INDEX index_otp_challenges_on_key_and_version ON public.otp_challenges USING btree (key, version);

--
-- Name: index_search_entries_on_account_id_ngram_submission; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX index_search_entries_on_account_id_ngram_submission ON public.search_entries USING gin (account_id, tsvector) WHERE ((record_type)::text = 'Submission'::text);

--
-- Name: index_search_entries_on_account_id_ngram_submitter; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX index_search_entries_on_account_id_ngram_submitter ON public.search_entries USING gin (account_id, tsvector) WHERE ((record_type)::text = 'Submitter'::text);

--
-- Name: index_search_entries_on_account_id_ngram_template; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX index_search_entries_on_account_id_ngram_template ON public.search_entries USING gin (account_id, tsvector) WHERE ((record_type)::text = 'Template'::text);

--
-- Name: index_search_entries_on_account_id_tsvector_submission; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX index_search_entries_on_account_id_tsvector_submission ON public.search_entries USING gin (account_id, tsvector) WHERE ((record_type)::text = 'Submission'::text);

--
-- Name: index_search_entries_on_account_id_tsvector_submitter; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX index_search_entries_on_account_id_tsvector_submitter ON public.search_entries USING gin (account_id, tsvector) WHERE ((record_type)::text = 'Submitter'::text);

--
-- Name: index_search_entries_on_account_id_tsvector_template; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX index_search_entries_on_account_id_tsvector_template ON public.search_entries USING gin (account_id, tsvector) WHERE ((record_type)::text = 'Template'::text);

--
-- Name: index_search_entries_on_record_id_and_record_type; Type: INDEX; Schema: public; Owner: -
--

CREATE UNIQUE INDEX index_search_entries_on_record_id_and_record_type ON public.search_entries USING btree (record_id, record_type);

--
-- Name: index_submission_events_on_account_id; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX index_submission_events_on_account_id ON public.submission_events USING btree (account_id);

--
-- Name: index_submission_events_on_created_at; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX index_submission_events_on_created_at ON public.submission_events USING btree (created_at);

--
-- Name: index_submission_events_on_submission_id; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX index_submission_events_on_submission_id ON public.submission_events USING btree (submission_id);

--
-- Name: index_submission_events_on_submitter_id; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX index_submission_events_on_submitter_id ON public.submission_events USING btree (submitter_id);

--
-- Name: index_submissions_events_on_sms_event_types; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX index_submissions_events_on_sms_event_types ON public.submission_events USING btree (account_id, created_at) WHERE ((event_type)::text = ANY ((ARRAY['send_sms'::character varying, 'send_2fa_sms'::character varying])::text[]));

--
-- Name: index_submissions_on_account_id_and_completed_at; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX index_submissions_on_account_id_and_completed_at ON public.submissions USING btree (account_id, completed_at) WHERE ((completed_at IS NOT NULL) AND (archived_at IS NULL));

--
-- Name: index_submissions_on_account_id_and_id; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX index_submissions_on_account_id_and_id ON public.submissions USING btree (account_id, id);

--
-- Name: index_submissions_on_account_id_and_id_pending; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX index_submissions_on_account_id_and_id_pending ON public.submissions USING btree (account_id, id) WHERE ((completed_at IS NULL) AND (archived_at IS NULL));

--
-- Name: index_submissions_on_account_id_and_template_id_and_id; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX index_submissions_on_account_id_and_template_id_and_id ON public.submissions USING btree (account_id, template_id, id) WHERE (archived_at IS NULL);

--
-- Name: index_submissions_on_account_id_and_template_id_and_id_archived; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX index_submissions_on_account_id_and_template_id_and_id_archived ON public.submissions USING btree (account_id, template_id, id) WHERE (archived_at IS NOT NULL);

--
-- Name: index_submissions_on_created_at; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX index_submissions_on_created_at ON public.submissions USING btree (created_at);

--
-- Name: index_submissions_on_created_by_user_id; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX index_submissions_on_created_by_user_id ON public.submissions USING btree (created_by_user_id);

--
-- Name: index_submissions_on_slug; Type: INDEX; Schema: public; Owner: -
--

CREATE UNIQUE INDEX index_submissions_on_slug ON public.submissions USING btree (slug);

--
-- Name: index_submissions_on_template_id; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX index_submissions_on_template_id ON public.submissions USING btree (template_id);

--
-- Name: index_submitter_versions_on_slug; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX index_submitter_versions_on_slug ON public.submitter_versions USING btree (slug);

--
-- Name: index_submitter_versions_on_submitter_id; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX index_submitter_versions_on_submitter_id ON public.submitter_versions USING btree (submitter_id);

--
-- Name: index_submitters_on_account_id_and_completed_at; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX index_submitters_on_account_id_and_completed_at ON public.submitters USING btree (account_id, completed_at) WHERE (completed_at IS NOT NULL);

--
-- Name: index_submitters_on_account_id_and_id; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX index_submitters_on_account_id_and_id ON public.submitters USING btree (account_id, id);

--
-- Name: index_submitters_on_email_and_template_id; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX index_submitters_on_email_and_template_id ON public.submitters USING btree (email, template_id) WHERE (email IS NOT NULL);

--
-- Name: index_submitters_on_external_id; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX index_submitters_on_external_id ON public.submitters USING btree (external_id);

--
-- Name: index_submitters_on_slug; Type: INDEX; Schema: public; Owner: -
--

CREATE UNIQUE INDEX index_submitters_on_slug ON public.submitters USING btree (slug);

--
-- Name: index_submitters_on_submission_id; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX index_submitters_on_submission_id ON public.submitters USING btree (submission_id);

--
-- Name: index_submitters_on_template_id_and_id; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX index_submitters_on_template_id_and_id ON public.submitters USING btree (template_id, id);

--
-- Name: index_template_accesses_on_template_id_and_user_id; Type: INDEX; Schema: public; Owner: -
--

CREATE UNIQUE INDEX index_template_accesses_on_template_id_and_user_id ON public.template_accesses USING btree (template_id, user_id);

--
-- Name: index_template_folders_on_account_id; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX index_template_folders_on_account_id ON public.template_folders USING btree (account_id);

--
-- Name: index_template_folders_on_author_id; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX index_template_folders_on_author_id ON public.template_folders USING btree (author_id);

--
-- Name: index_template_folders_on_parent_folder_id; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX index_template_folders_on_parent_folder_id ON public.template_folders USING btree (parent_folder_id);

--
-- Name: index_template_sharings_on_account_id_and_template_id; Type: INDEX; Schema: public; Owner: -
--

CREATE UNIQUE INDEX index_template_sharings_on_account_id_and_template_id ON public.template_sharings USING btree (account_id, template_id);

--
-- Name: index_template_sharings_on_template_id; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX index_template_sharings_on_template_id ON public.template_sharings USING btree (template_id);

--
-- Name: index_template_versions_on_account_id; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX index_template_versions_on_account_id ON public.template_versions USING btree (account_id);

--
-- Name: index_template_versions_on_author_id; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX index_template_versions_on_author_id ON public.template_versions USING btree (author_id);

--
-- Name: index_template_versions_on_template_id_and_sha1; Type: INDEX; Schema: public; Owner: -
--

CREATE UNIQUE INDEX index_template_versions_on_template_id_and_sha1 ON public.template_versions USING btree (template_id, sha1);

--
-- Name: index_templates_on_account_id; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX index_templates_on_account_id ON public.templates USING btree (account_id);

--
-- Name: index_templates_on_account_id_and_folder_id_and_id; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX index_templates_on_account_id_and_folder_id_and_id ON public.templates USING btree (account_id, folder_id, id) WHERE (archived_at IS NULL);

--
-- Name: index_templates_on_account_id_and_id_archived; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX index_templates_on_account_id_and_id_archived ON public.templates USING btree (account_id, id) WHERE (archived_at IS NOT NULL);

--
-- Name: index_templates_on_author_id; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX index_templates_on_author_id ON public.templates USING btree (author_id);

--
-- Name: index_templates_on_external_id; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX index_templates_on_external_id ON public.templates USING btree (external_id);

--
-- Name: index_templates_on_folder_id; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX index_templates_on_folder_id ON public.templates USING btree (folder_id);

--
-- Name: index_templates_on_slug; Type: INDEX; Schema: public; Owner: -
--

CREATE UNIQUE INDEX index_templates_on_slug ON public.templates USING btree (slug);

--
-- Name: index_user_configs_on_user_id; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX index_user_configs_on_user_id ON public.user_configs USING btree (user_id);

--
-- Name: index_user_configs_on_user_id_and_key; Type: INDEX; Schema: public; Owner: -
--

CREATE UNIQUE INDEX index_user_configs_on_user_id_and_key ON public.user_configs USING btree (user_id, key);

--
-- Name: index_users_on_account_id; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX index_users_on_account_id ON public.users USING btree (account_id);

--
-- Name: index_users_on_email; Type: INDEX; Schema: public; Owner: -
--

CREATE UNIQUE INDEX index_users_on_email ON public.users USING btree (email);

--
-- Name: index_users_on_reset_password_token; Type: INDEX; Schema: public; Owner: -
--

CREATE UNIQUE INDEX index_users_on_reset_password_token ON public.users USING btree (reset_password_token);

--
-- Name: index_users_on_unlock_token; Type: INDEX; Schema: public; Owner: -
--

CREATE UNIQUE INDEX index_users_on_unlock_token ON public.users USING btree (unlock_token);

--
-- Name: index_users_on_uuid; Type: INDEX; Schema: public; Owner: -
--

CREATE UNIQUE INDEX index_users_on_uuid ON public.users USING btree (uuid);

--
-- Name: index_webhook_attempts_on_webhook_event_id; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX index_webhook_attempts_on_webhook_event_id ON public.webhook_attempts USING btree (webhook_event_id);

--
-- Name: index_webhook_events_error; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX index_webhook_events_error ON public.webhook_events USING btree (webhook_url_id, id) WHERE ((status)::text = 'error'::text);

--
-- Name: index_webhook_events_on_uuid_and_webhook_url_id; Type: INDEX; Schema: public; Owner: -
--

CREATE UNIQUE INDEX index_webhook_events_on_uuid_and_webhook_url_id ON public.webhook_events USING btree (uuid, webhook_url_id);

--
-- Name: index_webhook_events_on_webhook_url_id_and_id; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX index_webhook_events_on_webhook_url_id_and_id ON public.webhook_events USING btree (webhook_url_id, id);

--
-- Name: index_webhook_urls_on_account_id; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX index_webhook_urls_on_account_id ON public.webhook_urls USING btree (account_id);

--
-- Name: index_webhook_urls_on_sha1; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX index_webhook_urls_on_sha1 ON public.webhook_urls USING btree (sha1);

--
-- Name: on_session_and_sensitive_chronologically; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX on_session_and_sensitive_chronologically ON public.console1984_commands USING btree (session_id, created_at, sensitive_access_id);

--
-- Name: submissions_account_template_stats; Type: STATISTICS; Schema: public; Owner: -
--

CREATE STATISTICS public.submissions_account_template_stats (ndistinct, dependencies) ON template_id, account_id FROM public.submissions;

--
-- Name: document_generation_events fk_rails_085330ed31; Type: FK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.document_generation_events
    ADD CONSTRAINT fk_rails_085330ed31 FOREIGN KEY (submitter_id) REFERENCES public.submitters(id);

--
-- Name: email_message_assets fk_rails_0974f17130; Type: FK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.email_message_assets
    ADD CONSTRAINT fk_rails_0974f17130 FOREIGN KEY (account_id) REFERENCES public.accounts(id);

--
-- Name: template_accesses fk_rails_0f863123fb; Type: FK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.template_accesses
    ADD CONSTRAINT fk_rails_0f863123fb FOREIGN KEY (template_id) REFERENCES public.templates(id);

--
-- Name: account_accesses fk_rails_176557ded0; Type: FK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.account_accesses
    ADD CONSTRAINT fk_rails_176557ded0 FOREIGN KEY (account_id) REFERENCES public.accounts(id);

--
-- Name: dynamic_documents fk_rails_1c8ce51bb9; Type: FK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.dynamic_documents
    ADD CONSTRAINT fk_rails_1c8ce51bb9 FOREIGN KEY (template_id) REFERENCES public.templates(id);

--
-- Name: oauth_access_grants fk_rails_330c32d8d9; Type: FK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.oauth_access_grants
    ADD CONSTRAINT fk_rails_330c32d8d9 FOREIGN KEY (resource_owner_id) REFERENCES public.users(id);

--
-- Name: submission_events fk_rails_35626e1b39; Type: FK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.submission_events
    ADD CONSTRAINT fk_rails_35626e1b39 FOREIGN KEY (submitter_id) REFERENCES public.submitters(id);

--
-- Name: account_linked_accounts fk_rails_3c40e05fc4; Type: FK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.account_linked_accounts
    ADD CONSTRAINT fk_rails_3c40e05fc4 FOREIGN KEY (linked_account_id) REFERENCES public.accounts(id);

--
-- Name: email_messages fk_rails_409a34bccd; Type: FK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.email_messages
    ADD CONSTRAINT fk_rails_409a34bccd FOREIGN KEY (author_id) REFERENCES public.users(id);

--
-- Name: template_versions fk_rails_442d090ca3; Type: FK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.template_versions
    ADD CONSTRAINT fk_rails_442d090ca3 FOREIGN KEY (account_id) REFERENCES public.accounts(id);

--
-- Name: dynamic_document_versions fk_rails_477b528bcd; Type: FK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.dynamic_document_versions
    ADD CONSTRAINT fk_rails_477b528bcd FOREIGN KEY (dynamic_document_id) REFERENCES public.dynamic_documents(id);

--
-- Name: user_configs fk_rails_5cf2a5cf3f; Type: FK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.user_configs
    ADD CONSTRAINT fk_rails_5cf2a5cf3f FOREIGN KEY (user_id) REFERENCES public.users(id);

--
-- Name: users fk_rails_61ac11da2b; Type: FK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.users
    ADD CONSTRAINT fk_rails_61ac11da2b FOREIGN KEY (account_id) REFERENCES public.accounts(id);

--
-- Name: template_folders fk_rails_61bf58d5da; Type: FK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.template_folders
    ADD CONSTRAINT fk_rails_61bf58d5da FOREIGN KEY (author_id) REFERENCES public.users(id);

--
-- Name: templates fk_rails_62c324200c; Type: FK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.templates
    ADD CONSTRAINT fk_rails_62c324200c FOREIGN KEY (author_id) REFERENCES public.users(id);

--
-- Name: webhook_urls fk_rails_65d3485cdc; Type: FK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.webhook_urls
    ADD CONSTRAINT fk_rails_65d3485cdc FOREIGN KEY (account_id) REFERENCES public.accounts(id);

--
-- Name: submissions fk_rails_6775c667db; Type: FK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.submissions
    ADD CONSTRAINT fk_rails_6775c667db FOREIGN KEY (created_by_user_id) REFERENCES public.users(id);

--
-- Name: oauth_access_tokens fk_rails_732cb83ab7; Type: FK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.oauth_access_tokens
    ADD CONSTRAINT fk_rails_732cb83ab7 FOREIGN KEY (application_id) REFERENCES public.oauth_applications(id);

--
-- Name: template_versions fk_rails_7eb02752f3; Type: FK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.template_versions
    ADD CONSTRAINT fk_rails_7eb02752f3 FOREIGN KEY (template_id) REFERENCES public.templates(id);

--
-- Name: email_messages fk_rails_7ffd76ae80; Type: FK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.email_messages
    ADD CONSTRAINT fk_rails_7ffd76ae80 FOREIGN KEY (account_id) REFERENCES public.accounts(id);

--
-- Name: template_folders fk_rails_87e6045a21; Type: FK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.template_folders
    ADD CONSTRAINT fk_rails_87e6045a21 FOREIGN KEY (account_id) REFERENCES public.accounts(id);

--
-- Name: access_tokens fk_rails_96fc070778; Type: FK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.access_tokens
    ADD CONSTRAINT fk_rails_96fc070778 FOREIGN KEY (user_id) REFERENCES public.users(id);

--
-- Name: encrypted_configs fk_rails_970191b375; Type: FK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.encrypted_configs
    ADD CONSTRAINT fk_rails_970191b375 FOREIGN KEY (account_id) REFERENCES public.accounts(id);

--
-- Name: active_storage_variant_records fk_rails_993965df05; Type: FK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.active_storage_variant_records
    ADD CONSTRAINT fk_rails_993965df05 FOREIGN KEY (blob_id) REFERENCES public.active_storage_blobs(id);

--
-- Name: submitters fk_rails_9a9fdc7d97; Type: FK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.submitters
    ADD CONSTRAINT fk_rails_9a9fdc7d97 FOREIGN KEY (submission_id) REFERENCES public.submissions(id);

--
-- Name: account_configs fk_rails_a2acef1258; Type: FK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.account_configs
    ADD CONSTRAINT fk_rails_a2acef1258 FOREIGN KEY (account_id) REFERENCES public.accounts(id);

--
-- Name: template_sharings fk_rails_a8b8b5d769; Type: FK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.template_sharings
    ADD CONSTRAINT fk_rails_a8b8b5d769 FOREIGN KEY (template_id) REFERENCES public.templates(id);

--
-- Name: encrypted_user_configs fk_rails_af70f8b679; Type: FK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.encrypted_user_configs
    ADD CONSTRAINT fk_rails_af70f8b679 FOREIGN KEY (user_id) REFERENCES public.users(id);

--
-- Name: template_folders fk_rails_af7badda67; Type: FK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.template_folders
    ADD CONSTRAINT fk_rails_af7badda67 FOREIGN KEY (parent_folder_id) REFERENCES public.template_folders(id);

--
-- Name: oauth_access_grants fk_rails_b4b53e07b8; Type: FK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.oauth_access_grants
    ADD CONSTRAINT fk_rails_b4b53e07b8 FOREIGN KEY (application_id) REFERENCES public.oauth_applications(id);

--
-- Name: account_linked_accounts fk_rails_babfe524b4; Type: FK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.account_linked_accounts
    ADD CONSTRAINT fk_rails_babfe524b4 FOREIGN KEY (account_id) REFERENCES public.accounts(id);

--
-- Name: submission_events fk_rails_bc10565389; Type: FK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.submission_events
    ADD CONSTRAINT fk_rails_bc10565389 FOREIGN KEY (submission_id) REFERENCES public.submissions(id);

--
-- Name: active_storage_attachments fk_rails_c3b3935057; Type: FK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.active_storage_attachments
    ADD CONSTRAINT fk_rails_c3b3935057 FOREIGN KEY (blob_id) REFERENCES public.active_storage_blobs(id);

--
-- Name: document_metadata fk_rails_c5b3aa20a5; Type: FK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.document_metadata
    ADD CONSTRAINT fk_rails_c5b3aa20a5 FOREIGN KEY (account_id) REFERENCES public.accounts(id);

--
-- Name: submissions fk_rails_e231d41194; Type: FK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.submissions
    ADD CONSTRAINT fk_rails_e231d41194 FOREIGN KEY (template_id) REFERENCES public.templates(id);

--
-- Name: submission_events fk_rails_e5af398185; Type: FK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.submission_events
    ADD CONSTRAINT fk_rails_e5af398185 FOREIGN KEY (account_id) REFERENCES public.accounts(id);

--
-- Name: email_events fk_rails_ebcdb85e34; Type: FK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.email_events
    ADD CONSTRAINT fk_rails_ebcdb85e34 FOREIGN KEY (account_id) REFERENCES public.accounts(id);

--
-- Name: oauth_access_tokens fk_rails_ee63f25419; Type: FK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.oauth_access_tokens
    ADD CONSTRAINT fk_rails_ee63f25419 FOREIGN KEY (resource_owner_id) REFERENCES public.users(id);

--
-- Name: submitter_versions fk_rails_ef8d29fcba; Type: FK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.submitter_versions
    ADD CONSTRAINT fk_rails_ef8d29fcba FOREIGN KEY (submitter_id) REFERENCES public.submitters(id);

--
-- Name: templates fk_rails_efe27d1756; Type: FK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.templates
    ADD CONSTRAINT fk_rails_efe27d1756 FOREIGN KEY (folder_id) REFERENCES public.template_folders(id);

--
-- Name: template_versions fk_rails_f08b69c336; Type: FK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.template_versions
    ADD CONSTRAINT fk_rails_f08b69c336 FOREIGN KEY (author_id) REFERENCES public.users(id);

--
-- Name: mcp_tokens fk_rails_f562cf5244; Type: FK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.mcp_tokens
    ADD CONSTRAINT fk_rails_f562cf5244 FOREIGN KEY (user_id) REFERENCES public.users(id);

--
-- Name: templates fk_rails_fda62a9821; Type: FK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.templates
    ADD CONSTRAINT fk_rails_fda62a9821 FOREIGN KEY (account_id) REFERENCES public.accounts(id);

--
-- Data for Name: ar_internal_metadata; Type: TABLE DATA; Schema: public; Owner: -
--

INSERT INTO public.ar_internal_metadata VALUES ('environment', 'production', '2026-11-06 23:17:31.377408', '2026-11-06 23:17:31.37741');

--
-- Data for Name: schema_migrations; Type: TABLE DATA; Schema: public; Owner: -
--

INSERT INTO public.schema_migrations VALUES ('20230515182743');
INSERT INTO public.schema_migrations VALUES ('20230515182744');
INSERT INTO public.schema_migrations VALUES ('20230515193039');
INSERT INTO public.schema_migrations VALUES ('20230515205356');
INSERT INTO public.schema_migrations VALUES ('20230516180929');
INSERT INTO public.schema_migrations VALUES ('20230519144036');
INSERT INTO public.schema_migrations VALUES ('20230612182744');
INSERT INTO public.schema_migrations VALUES ('20230701075115');
INSERT INTO public.schema_migrations VALUES ('20230726062428');
INSERT INTO public.schema_migrations VALUES ('20230803200825');
INSERT INTO public.schema_migrations VALUES ('20230805124454');
INSERT INTO public.schema_migrations VALUES ('20230806140534');
INSERT INTO public.schema_migrations VALUES ('20230815190540');
INSERT INTO public.schema_migrations VALUES ('20230819113427');
INSERT INTO public.schema_migrations VALUES ('20230819190316');
INSERT INTO public.schema_migrations VALUES ('20230902171216');
INSERT INTO public.schema_migrations VALUES ('20230909213212');
INSERT INTO public.schema_migrations VALUES ('20230910084410');
INSERT INTO public.schema_migrations VALUES ('20230915200635');
INSERT INTO public.schema_migrations VALUES ('20230920195319');
INSERT INTO public.schema_migrations VALUES ('20230920202947');
INSERT INTO public.schema_migrations VALUES ('20230922072041');
INSERT INTO public.schema_migrations VALUES ('20230924184657');
INSERT INTO public.schema_migrations VALUES ('20231007052818');
INSERT INTO public.schema_migrations VALUES ('20231017213639');
INSERT INTO public.schema_migrations VALUES ('20231102171817');
INSERT INTO public.schema_migrations VALUES ('20231112224432');
INSERT INTO public.schema_migrations VALUES ('20231119222105');
INSERT INTO public.schema_migrations VALUES ('20231122203341');
INSERT INTO public.schema_migrations VALUES ('20231122203347');
INSERT INTO public.schema_migrations VALUES ('20231122212612');
INSERT INTO public.schema_migrations VALUES ('20231229220819');
INSERT INTO public.schema_migrations VALUES ('20240120192055');
INSERT INTO public.schema_migrations VALUES ('20240131212010');
INSERT INTO public.schema_migrations VALUES ('20240201210319');
INSERT INTO public.schema_migrations VALUES ('20240203113454');
INSERT INTO public.schema_migrations VALUES ('20240203113455');
INSERT INTO public.schema_migrations VALUES ('20240218082157');
INSERT INTO public.schema_migrations VALUES ('20240228074821');
INSERT INTO public.schema_migrations VALUES ('20240228083356');
INSERT INTO public.schema_migrations VALUES ('20240405165329');
INSERT INTO public.schema_migrations VALUES ('20240416170023');
INSERT INTO public.schema_migrations VALUES ('20240428072623');
INSERT INTO public.schema_migrations VALUES ('20240428112400');
INSERT INTO public.schema_migrations VALUES ('20240604070648');
INSERT INTO public.schema_migrations VALUES ('20240624102526');
INSERT INTO public.schema_migrations VALUES ('20240714172222');
INSERT INTO public.schema_migrations VALUES ('20240720063826');
INSERT INTO public.schema_migrations VALUES ('20240720063827');
INSERT INTO public.schema_migrations VALUES ('20240801125558');
INSERT INTO public.schema_migrations VALUES ('20240816064633');
INSERT INTO public.schema_migrations VALUES ('20240816072859');
INSERT INTO public.schema_migrations VALUES ('20240816075917');
INSERT INTO public.schema_migrations VALUES ('20240816121641');
INSERT INTO public.schema_migrations VALUES ('20240820180922');
INSERT INTO public.schema_migrations VALUES ('20241018115034');
INSERT INTO public.schema_migrations VALUES ('20241022125135');
INSERT INTO public.schema_migrations VALUES ('20241026161207');
INSERT INTO public.schema_migrations VALUES ('20241028162000');
INSERT INTO public.schema_migrations VALUES ('20241029192232');
INSERT INTO public.schema_migrations VALUES ('20241207172237');
INSERT INTO public.schema_migrations VALUES ('20250225111255');
INSERT INTO public.schema_migrations VALUES ('20250518070555');
INSERT INTO public.schema_migrations VALUES ('20250523121121');
INSERT INTO public.schema_migrations VALUES ('20250527102542');
INSERT INTO public.schema_migrations VALUES ('20250527102550');
INSERT INTO public.schema_migrations VALUES ('20250530080846');
INSERT INTO public.schema_migrations VALUES ('20250531085328');
INSERT INTO public.schema_migrations VALUES ('20250603105556');
INSERT INTO public.schema_migrations VALUES ('20250608163157');
INSERT INTO public.schema_migrations VALUES ('20250613160132');
INSERT INTO public.schema_migrations VALUES ('20250615091654');
INSERT INTO public.schema_migrations VALUES ('20250617072547');
INSERT INTO public.schema_migrations VALUES ('20250617074820');
INSERT INTO public.schema_migrations VALUES ('20250617075609');
INSERT INTO public.schema_migrations VALUES ('20250618085322');
INSERT INTO public.schema_migrations VALUES ('20250627130628');
INSERT INTO public.schema_migrations VALUES ('20250718121133');
INSERT INTO public.schema_migrations VALUES ('20250831125322');
INSERT INTO public.schema_migrations VALUES ('20250901110606');
INSERT INTO public.schema_migrations VALUES ('20250912090605');
INSERT INTO public.schema_migrations VALUES ('20250915060548');
INSERT INTO public.schema_migrations VALUES ('20250922053744');
INSERT INTO public.schema_migrations VALUES ('20251121090556');
INSERT INTO public.schema_migrations VALUES ('20251121092044');
INSERT INTO public.schema_migrations VALUES ('20251121093511');
INSERT INTO public.schema_migrations VALUES ('20251121113910');
INSERT INTO public.schema_migrations VALUES ('20251125194305');
INSERT INTO public.schema_migrations VALUES ('20260206100322');
INSERT INTO public.schema_migrations VALUES ('20260216162053');
INSERT INTO public.schema_migrations VALUES ('20260224120000');
INSERT INTO public.schema_migrations VALUES ('20260226193537');
INSERT INTO public.schema_migrations VALUES ('20260327100000');
INSERT INTO public.schema_migrations VALUES ('20260416100000');
INSERT INTO public.schema_migrations VALUES ('20260506120000');
INSERT INTO public.schema_migrations VALUES ('20260506121640');
INSERT INTO public.schema_migrations VALUES ('20260627065517');
INSERT INTO public.schema_migrations VALUES ('20260627083558');
INSERT INTO public.schema_migrations VALUES ('20260628120000');
INSERT INTO public.schema_migrations VALUES ('20260701123007');
INSERT INTO public.schema_migrations VALUES ('20260701154120');
INSERT INTO public.schema_migrations VALUES ('20260701165617');
INSERT INTO public.schema_migrations VALUES ('20260707055354');
INSERT INTO public.schema_migrations VALUES ('20260819091500');
INSERT INTO public.schema_migrations VALUES ('20260930061927');
INSERT INTO public.schema_migrations VALUES ('20261025120000');
INSERT INTO public.schema_migrations VALUES ('20261025120001');
INSERT INTO public.schema_migrations VALUES ('20261025120002');
