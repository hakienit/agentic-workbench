-- 0001 baseline: the 28 tables of docs/p0/07 sections 3.1 to 3.7 (WB-001 contract 2.11, C6).
--
-- Run by the migration runner (crates/wb-store/src/migrate.rs) under the owner role, inside one
-- transaction, with the advisory lock held. This file contains no BEGIN or COMMIT. Never edit it
-- after it is merged: change the schema with a new, higher-numbered file.
--
-- Conventions (07 section 1): ids are uuid supplied by the writer (no defaults, no sequences);
-- times are timestamptz; enums are text with CHECK; nullable composite foreign keys are
-- MATCH SIMPLE, so a CHECK keeps the inner column set whenever the outer one is.

-- Preconditions: fail loudly, before anything is created.
DO $$
BEGIN
    IF current_setting('server_version_num')::int < 150000 THEN
        RAISE EXCEPTION 'migration 0001 needs PostgreSQL 15 or newer (NULLS NOT DISTINCT), found %',
            current_setting('server_version');
    END IF;
    IF NOT EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'wb_app') THEN
        RAISE EXCEPTION 'role wb_app does not exist: create it (LOGIN, no other attribute) before running migrations';
    END IF;
    IF current_user = 'wb_app' THEN
        RAISE EXCEPTION 'migrations must not run as wb_app: use the owner role';
    END IF;
    IF EXISTS (
        SELECT 1 FROM pg_roles
        WHERE rolname = 'wb_app' AND (rolsuper OR rolcreaterole OR rolcreatedb OR rolbypassrls)
    ) THEN
        RAISE EXCEPTION 'role wb_app must have no SUPERUSER, CREATEROLE, CREATEDB or BYPASSRLS attribute';
    END IF;
END
$$;

CREATE EXTENSION IF NOT EXISTS citext;

-- ---------------------------------------------------------------------------------------------
-- 3.1 Tenancy and users
-- ---------------------------------------------------------------------------------------------

CREATE TABLE organization (
    id             uuid PRIMARY KEY,
    slug           text NOT NULL UNIQUE,
    name           text NOT NULL,
    default_policy jsonb,
    created_at     timestamptz NOT NULL DEFAULT now(),
    archived_at    timestamptz
);

CREATE TABLE workspace (
    id              uuid PRIMARY KEY,
    organization_id uuid NOT NULL REFERENCES organization (id),
    slug            text NOT NULL,
    name            text NOT NULL,
    default_policy  jsonb,
    created_at      timestamptz NOT NULL DEFAULT now(),
    archived_at     timestamptz,
    UNIQUE (organization_id, slug),
    UNIQUE (id, organization_id)
);

CREATE TABLE app_user (
    id                    uuid PRIMARY KEY,
    email                 citext NOT NULL UNIQUE,
    display_name          text NOT NULL,
    password_hash         text NOT NULL,
    status                text NOT NULL DEFAULT 'active' CHECK (status IN ('active', 'disabled')),
    is_installation_admin boolean NOT NULL DEFAULT false,
    created_at            timestamptz NOT NULL DEFAULT now(),
    last_login_at         timestamptz
);

-- repo_secret_ref_id and its foreign key come at the end of the file (cycle with secret_ref).
CREATE TABLE project (
    id                  uuid PRIMARY KEY,
    organization_id     uuid NOT NULL,
    workspace_id        uuid NOT NULL,
    slug                text NOT NULL,
    name                text NOT NULL,
    description         text,
    repo_url            text CHECK (repo_url IS NULL OR repo_url LIKE 'https://%'),
    repo_secret_ref_id  uuid,
    repo_secret_purpose text GENERATED ALWAYS AS ('git_token'::text) STORED,
    default_policy      jsonb,
    created_by          uuid NOT NULL REFERENCES app_user (id),
    created_at          timestamptz NOT NULL DEFAULT now(),
    archived_at         timestamptz,
    UNIQUE (workspace_id, slug),
    UNIQUE (id, workspace_id, organization_id),
    -- target of the secret_ref tenancy key; same columns as the key above, minus the workspace
    UNIQUE (id, organization_id),
    FOREIGN KEY (workspace_id, organization_id) REFERENCES workspace (id, organization_id)
);

CREATE TABLE user_session (
    id           text PRIMARY KEY CHECK (id ~ '^[0-9a-f]{64}$'),  -- hex SHA-256 of the cookie value
    user_id      uuid NOT NULL REFERENCES app_user (id),
    created_at   timestamptz NOT NULL DEFAULT now(),
    expires_at   timestamptz NOT NULL,
    last_seen_at timestamptz NOT NULL DEFAULT now(),
    revoked_at   timestamptz
);
CREATE INDEX user_session_user_id_idx ON user_session (user_id);
CREATE INDEX user_session_expires_at_idx ON user_session (expires_at);

CREATE TABLE membership (
    id              uuid PRIMARY KEY,
    user_id         uuid NOT NULL REFERENCES app_user (id),
    organization_id uuid NOT NULL REFERENCES organization (id),
    workspace_id    uuid,
    project_id      uuid,
    role            text NOT NULL CHECK (role IN ('admin', 'maintainer', 'operator', 'viewer')),
    created_by      uuid REFERENCES app_user (id),
    created_at      timestamptz NOT NULL DEFAULT now(),
    CHECK (project_id IS NULL OR workspace_id IS NOT NULL),
    FOREIGN KEY (workspace_id, organization_id) REFERENCES workspace (id, organization_id),
    FOREIGN KEY (project_id, workspace_id, organization_id) REFERENCES project (id, workspace_id, organization_id)
);
CREATE UNIQUE INDEX membership_scope_key
    ON membership (user_id, organization_id, workspace_id, project_id) NULLS NOT DISTINCT;
CREATE INDEX membership_org_user_idx ON membership (organization_id, user_id);

-- ---------------------------------------------------------------------------------------------
-- 3.2 Node
-- ---------------------------------------------------------------------------------------------

CREATE TABLE execution_node (
    id                 uuid PRIMARY KEY,
    organization_id    uuid NOT NULL REFERENCES organization (id),
    workspace_id       uuid,
    name               text NOT NULL,
    kind               text NOT NULL CHECK (kind IN ('personal', 'shared')),
    owner_user_id      uuid REFERENCES app_user (id),
    status             text NOT NULL DEFAULT 'pending'
                       CHECK (status IN ('pending', 'online', 'unreachable', 'disabled')),
    cert_serial        text,
    prev_cert_serial   text,
    cert_first_used_at timestamptz,
    activated_at       timestamptz,
    activated_by       uuid REFERENCES app_user (id),
    pubkey_sha256      text,
    disabled_by        uuid REFERENCES app_user (id),
    cert_expires_at    timestamptz,
    last_boot_id       uuid,
    last_heartbeat_at  timestamptz,
    daemon_version     text,
    protocol_version   text,
    os                 text,
    arch               text,
    capacity_total     integer NOT NULL DEFAULT 0 CHECK (capacity_total >= 0),
    capacity_used      integer NOT NULL DEFAULT 0 CHECK (capacity_used >= 0),
    enrolled_at        timestamptz,
    disabled_at        timestamptz,
    created_at         timestamptz NOT NULL DEFAULT now(),
    CHECK (kind <> 'personal' OR owner_user_id IS NOT NULL),
    -- target of the organization-scoped node keys (D23)
    UNIQUE (id, organization_id),
    FOREIGN KEY (workspace_id, organization_id) REFERENCES workspace (id, organization_id)
);
CREATE INDEX execution_node_org_status_idx ON execution_node (organization_id, status);
CREATE INDEX execution_node_heartbeat_idx ON execution_node (last_heartbeat_at) WHERE status = 'online';

CREATE TABLE node_capability (
    node_id     uuid NOT NULL REFERENCES execution_node (id),
    key         text NOT NULL,
    value       jsonb NOT NULL,
    reported_at timestamptz NOT NULL DEFAULT now(),
    PRIMARY KEY (node_id, key)
);

CREATE TABLE enrollment_token (
    id               uuid PRIMARY KEY,
    organization_id  uuid NOT NULL REFERENCES organization (id),
    token_hash       text NOT NULL UNIQUE CHECK (token_hash ~ '^[0-9a-f]{64}$'),
    node_kind        text NOT NULL CHECK (node_kind IN ('personal', 'shared')),
    owner_user_id    uuid REFERENCES app_user (id),
    workspace_id     uuid,
    reenroll_node_id uuid,
    created_by       uuid NOT NULL REFERENCES app_user (id),
    created_at       timestamptz NOT NULL DEFAULT now(),
    expires_at       timestamptz NOT NULL,
    used_at          timestamptz,
    used_by_node_id  uuid,
    CHECK (node_kind <> 'personal' OR owner_user_id IS NOT NULL),
    FOREIGN KEY (workspace_id, organization_id) REFERENCES workspace (id, organization_id),
    FOREIGN KEY (reenroll_node_id, organization_id) REFERENCES execution_node (id, organization_id),
    FOREIGN KEY (used_by_node_id, organization_id) REFERENCES execution_node (id, organization_id)
);

CREATE TABLE pki_ca (
    id                 uuid PRIMARY KEY,
    cert_pem           text NOT NULL,
    fingerprint_sha256 text NOT NULL,
    key_ciphertext     bytea NOT NULL,
    wrapped_dek        bytea NOT NULL,
    key_id             text NOT NULL,
    not_after          timestamptz NOT NULL,
    created_at         timestamptz NOT NULL DEFAULT now(),
    retired_at         timestamptz
);
-- At most one active CA in P0 (rotation is later, 08 open decision 4).
CREATE UNIQUE INDEX pki_ca_one_active_key ON pki_ca ((true)) WHERE retired_at IS NULL;

CREATE TABLE node_project_consent (
    id              uuid PRIMARY KEY,
    organization_id uuid NOT NULL,
    workspace_id    uuid NOT NULL,
    project_id      uuid NOT NULL,
    node_id         uuid NOT NULL,
    granted_by      uuid NOT NULL REFERENCES app_user (id),
    scope           jsonb NOT NULL,
    granted_at      timestamptz NOT NULL DEFAULT now(),
    revoked_at      timestamptz,
    FOREIGN KEY (project_id, workspace_id, organization_id) REFERENCES project (id, workspace_id, organization_id),
    FOREIGN KEY (node_id, organization_id) REFERENCES execution_node (id, organization_id)
);
CREATE UNIQUE INDEX node_project_consent_active_key
    ON node_project_consent (node_id, project_id) WHERE revoked_at IS NULL;

-- ---------------------------------------------------------------------------------------------
-- 3.3 Agent
-- ---------------------------------------------------------------------------------------------

CREATE TABLE agent_framework (
    id           text PRIMARY KEY CHECK (id ~ '^[a-z][a-z0-9-]{0,62}$'),
    adapter_impl text CHECK (adapter_impl IN ('claude_code', 'acp')),  -- NULL: placeholder, no adapter in P0
    display_name text NOT NULL,
    enabled      boolean NOT NULL DEFAULT false,
    min_version  text,
    created_at   timestamptz NOT NULL DEFAULT now()
);

CREATE TABLE agent_definition (
    id              uuid PRIMARY KEY,
    organization_id uuid NOT NULL REFERENCES organization (id),
    workspace_id    uuid,
    project_id      uuid,
    name            text NOT NULL,
    version         integer NOT NULL CHECK (version >= 1),
    framework_id    text NOT NULL REFERENCES agent_framework (id),
    prompt_template text NOT NULL,
    tools           jsonb NOT NULL DEFAULT '[]',
    output_schema   jsonb,
    default_policy  jsonb,
    model           text,
    created_by      uuid NOT NULL REFERENCES app_user (id),
    created_at      timestamptz NOT NULL DEFAULT now(),
    archived_at     timestamptz,
    UNIQUE (organization_id, name, version),
    -- target of the organization-scoped agent_definition keys (D23)
    UNIQUE (id, organization_id),
    CHECK (project_id IS NULL OR workspace_id IS NOT NULL),
    FOREIGN KEY (workspace_id, organization_id) REFERENCES workspace (id, organization_id),
    FOREIGN KEY (project_id, workspace_id, organization_id) REFERENCES project (id, workspace_id, organization_id)
);

-- ---------------------------------------------------------------------------------------------
-- 3.4 Workflow
-- ---------------------------------------------------------------------------------------------

CREATE TABLE workflow_definition (
    id              uuid PRIMARY KEY,
    organization_id uuid NOT NULL,
    workspace_id    uuid NOT NULL,
    project_id      uuid NOT NULL,
    name            text NOT NULL,
    version         integer NOT NULL CHECK (version >= 1),
    spec            jsonb NOT NULL,
    spec_sha256     text NOT NULL,
    created_by      uuid NOT NULL REFERENCES app_user (id),
    created_at      timestamptz NOT NULL DEFAULT now(),
    archived_at     timestamptz,
    UNIQUE (project_id, name, version),
    -- target of the project-scoped workflow_run key (D23)
    UNIQUE (id, project_id),
    FOREIGN KEY (project_id, workspace_id, organization_id) REFERENCES project (id, workspace_id, organization_id)
);

CREATE TABLE workflow_run (
    id                     uuid PRIMARY KEY,
    organization_id        uuid NOT NULL,
    workspace_id           uuid NOT NULL,
    project_id             uuid NOT NULL,
    workflow_definition_id uuid NOT NULL,
    backend                text NOT NULL DEFAULT 'native' CHECK (backend IN ('native')),
    state                  text NOT NULL CHECK (state IN
        ('created', 'validating', 'ready', 'running', 'completed', 'failed', 'cancelled')),
    sub_state              text CHECK (sub_state IN
        ('suspended', 'waiting_for_approval', 'retrying', 'waiting_for_execution')),
    inputs                 jsonb NOT NULL DEFAULT '{}',
    result                 jsonb,
    failure                jsonb,
    cancel_requested_at    timestamptz,
    cancel_requested_by    uuid REFERENCES app_user (id),
    submitted_by           uuid NOT NULL REFERENCES app_user (id),
    idempotency_key        text NOT NULL,
    created_at             timestamptz NOT NULL DEFAULT now(),
    started_at             timestamptz,
    ended_at               timestamptz,
    UNIQUE (project_id, idempotency_key),
    -- target of the command key tied to the organization
    UNIQUE (id, organization_id),
    CHECK (sub_state IS NULL OR state = 'running'),
    FOREIGN KEY (project_id, workspace_id, organization_id) REFERENCES project (id, workspace_id, organization_id),
    FOREIGN KEY (workflow_definition_id, project_id) REFERENCES workflow_definition (id, project_id)
);
CREATE INDEX workflow_run_project_created_idx ON workflow_run (project_id, created_at DESC);
CREATE INDEX workflow_run_open_state_idx ON workflow_run (state)
    WHERE state NOT IN ('completed', 'failed', 'cancelled');

-- current_execution_id and its foreign key come at the end of the file (cycle with agent_execution).
CREATE TABLE workflow_task (
    id                   uuid PRIMARY KEY,
    run_id               uuid NOT NULL REFERENCES workflow_run (id),
    organization_id      uuid NOT NULL,
    workspace_id         uuid NOT NULL,
    project_id           uuid NOT NULL,
    task_key             text NOT NULL,
    state                text NOT NULL CHECK (state IN
        ('pending', 'running', 'waiting_for_approval', 'retrying', 'suspended',
         'completed', 'failed', 'skipped', 'cancelled')),
    depends_on           text[] NOT NULL DEFAULT '{}',
    agent_definition_id  uuid NOT NULL,
    idempotent           boolean NOT NULL,
    retry_policy         jsonb NOT NULL,
    retry_counts         jsonb NOT NULL DEFAULT '{}',
    current_execution_id uuid,
    result               jsonb,
    failure              jsonb,
    created_at           timestamptz NOT NULL DEFAULT now(),
    started_at           timestamptz,
    ended_at             timestamptz,
    UNIQUE (run_id, task_key),
    FOREIGN KEY (project_id, workspace_id, organization_id) REFERENCES project (id, workspace_id, organization_id),
    FOREIGN KEY (agent_definition_id, organization_id) REFERENCES agent_definition (id, organization_id)
);

-- ---------------------------------------------------------------------------------------------
-- 3.5 Execution (agent_execution is created before the tables that point at it)
-- ---------------------------------------------------------------------------------------------

CREATE TABLE execution_policy_snapshot (
    id              uuid PRIMARY KEY,
    organization_id uuid NOT NULL REFERENCES organization (id),
    project_id      uuid NOT NULL,
    schema_version  integer NOT NULL CHECK (schema_version >= 1),
    content         jsonb NOT NULL,
    content_sha256  text NOT NULL,
    isolation       text NOT NULL CHECK (isolation IN ('process', 'container')),
    credential_mode text NOT NULL CHECK (credential_mode IN ('cli-login', 'api-key')),
    created_at      timestamptz NOT NULL DEFAULT now(),
    -- target of the agent_execution snapshot key (D24)
    UNIQUE (id, project_id, credential_mode),
    FOREIGN KEY (project_id, organization_id) REFERENCES project (id, organization_id)
);

CREATE TABLE agent_execution (
    id                    uuid PRIMARY KEY,
    task_id               uuid NOT NULL REFERENCES workflow_task (id),
    run_id                uuid NOT NULL REFERENCES workflow_run (id),
    organization_id       uuid NOT NULL,
    workspace_id          uuid NOT NULL,
    project_id            uuid NOT NULL,
    parent_execution_id   uuid REFERENCES agent_execution (id),
    agent_definition_id   uuid NOT NULL,
    framework_id          text NOT NULL REFERENCES agent_framework (id),
    state                 text NOT NULL CHECK (state IN
        ('created', 'queued', 'assigned', 'running', 'waiting', 'completed', 'failed', 'cancelled')),
    policy_snapshot_id    uuid,
    credential_mode       text CHECK (credential_mode IN ('cli-login', 'api-key')),
    input                 jsonb NOT NULL,
    output                jsonb,
    error                 jsonb,
    usage                 jsonb,
    cancel_unconfirmed    boolean NOT NULL DEFAULT false,
    deferred_exit         jsonb,
    created_at            timestamptz NOT NULL DEFAULT now(),
    started_at            timestamptz,
    ended_at              timestamptz,
    -- lease group (ADR-0005 point 5)
    node_id               uuid,
    fence                 bigint NOT NULL DEFAULT 0 CHECK (fence >= 0),
    attempt               integer NOT NULL DEFAULT 0 CHECK (attempt >= 0),
    lease_expires_at      timestamptz,
    assigned_at           timestamptz,
    current_worker_id     uuid,
    last_rejected_node_id uuid REFERENCES execution_node (id),  -- ingest checks it against the session node (07 section 2)
    last_rejected_at      timestamptz,
    reconcile_started_at  timestamptz,
    -- target of the command key tied to the organization
    UNIQUE (id, organization_id),
    -- a subagent has no lease and no fence of its own
    CHECK (parent_execution_id IS NULL
           OR (node_id IS NULL AND lease_expires_at IS NULL AND fence = 0)),
    -- the snapshot link and its copied mode come together (D24); MATCH SIMPLE would skip the key below otherwise
    CHECK ((policy_snapshot_id IS NULL) = (credential_mode IS NULL)),
    FOREIGN KEY (project_id, workspace_id, organization_id) REFERENCES project (id, workspace_id, organization_id),
    FOREIGN KEY (node_id, organization_id) REFERENCES execution_node (id, organization_id),
    FOREIGN KEY (agent_definition_id, organization_id) REFERENCES agent_definition (id, organization_id),
    -- the snapshot belongs to the execution's project and the copied mode equals the snapshot's (D24)
    FOREIGN KEY (policy_snapshot_id, project_id, credential_mode)
        REFERENCES execution_policy_snapshot (id, project_id, credential_mode)
);
CREATE INDEX agent_execution_queued_idx ON agent_execution (created_at)
    WHERE state = 'queued' AND parent_execution_id IS NULL;
CREATE INDEX agent_execution_lease_idx ON agent_execution (lease_expires_at)
    WHERE state IN ('assigned', 'running', 'waiting') AND parent_execution_id IS NULL;
CREATE INDEX agent_execution_task_idx ON agent_execution (task_id);
CREATE INDEX agent_execution_parent_idx ON agent_execution (parent_execution_id);
CREATE INDEX agent_execution_node_active_idx ON agent_execution (node_id)
    WHERE state IN ('assigned', 'running', 'waiting');

CREATE TABLE worker_instance (
    id                 uuid PRIMARY KEY,
    organization_id    uuid NOT NULL REFERENCES organization (id),
    agent_execution_id uuid NOT NULL REFERENCES agent_execution (id),
    attempt            integer NOT NULL CHECK (attempt >= 0),
    fence              bigint NOT NULL CHECK (fence >= 0),
    node_id            uuid NOT NULL REFERENCES execution_node (id),
    daemon_boot_id     uuid,
    isolation_profile  text CHECK (isolation_profile IN ('process', 'container')),
    pid                integer,
    started_at         timestamptz,
    exited_at          timestamptz,
    exit_code          integer,
    exit_signal        text,
    resource_usage     jsonb,
    final_worker_seq   bigint,
    -- one workerId per (root execution, fence); a second row is a protocol violation
    -- (the key's leading column also serves lookups by agent_execution_id)
    UNIQUE (agent_execution_id, fence)
);

CREATE TABLE workflow_timer (
    id           uuid PRIMARY KEY,
    run_id       uuid NOT NULL REFERENCES workflow_run (id),
    task_id      uuid REFERENCES workflow_task (id),
    execution_id uuid REFERENCES agent_execution (id),
    kind         text NOT NULL CHECK (kind IN
        ('retry_backoff', 'approval_expiry', 'cancel_grace', 'execution_timeout', 'evidence_wait')),
    dedupe_key   text NOT NULL,
    due_at       timestamptz NOT NULL,
    fired_at     timestamptz,
    payload      jsonb NOT NULL DEFAULT '{}',
    created_at   timestamptz NOT NULL DEFAULT now(),
    UNIQUE (run_id, kind, dedupe_key)
);
CREATE INDEX workflow_timer_due_idx ON workflow_timer (due_at) WHERE fired_at IS NULL;

CREATE TABLE approval (
    id                  uuid PRIMARY KEY,
    organization_id     uuid NOT NULL,
    workspace_id        uuid NOT NULL,
    project_id          uuid NOT NULL,
    run_id              uuid NOT NULL REFERENCES workflow_run (id),
    task_id             uuid NOT NULL REFERENCES workflow_task (id),
    execution_id        uuid NOT NULL REFERENCES agent_execution (id),
    fence               bigint NOT NULL CHECK (fence >= 0),
    approval_request_id uuid NOT NULL,
    kind                text NOT NULL CHECK (kind IN ('shell_command')),
    request             jsonb NOT NULL,
    command_sha256      text NOT NULL,
    state               text NOT NULL DEFAULT 'pending'
                        CHECK (state IN ('pending', 'granted', 'rejected', 'expired', 'cancelled')),
    requested_at        timestamptz NOT NULL DEFAULT now(),
    expires_at          timestamptz NOT NULL,
    decided_by          uuid REFERENCES app_user (id),
    decided_at          timestamptz,
    decision_reason     text,
    UNIQUE (execution_id, approval_request_id),
    FOREIGN KEY (project_id, workspace_id, organization_id) REFERENCES project (id, workspace_id, organization_id)
);
CREATE INDEX approval_pending_idx ON approval (organization_id, requested_at) WHERE state = 'pending';

-- ---------------------------------------------------------------------------------------------
-- 3.6 Event and command
-- ---------------------------------------------------------------------------------------------

CREATE TABLE event_stream (
    stream_id          uuid PRIMARY KEY,
    kind               text NOT NULL CHECK (kind IN ('worker', 'daemon', 'run', 'node')),
    organization_id    uuid NOT NULL REFERENCES organization (id),
    node_id            uuid REFERENCES execution_node (id),
    workflow_run_id    uuid REFERENCES workflow_run (id),
    agent_execution_id uuid REFERENCES agent_execution (id),
    last_seq           bigint NOT NULL DEFAULT 0 CHECK (last_seq >= 0),
    created_at         timestamptz NOT NULL DEFAULT now(),
    closed_at          timestamptz
);

-- Append-only: foreign keys on every insert are a cost without a benefit (ingest checks ids, 06 section 5).
-- event_type and source_type are not CHECKed: the vocabulary is owned by 06 and grows by migration only
-- where 07 names it.
CREATE TABLE platform_event (
    stream_id       uuid NOT NULL REFERENCES event_stream (stream_id),
    seq             bigint NOT NULL CHECK (seq >= 1),
    event_id        uuid NOT NULL UNIQUE,
    event_type      text NOT NULL,
    schema_version  integer NOT NULL CHECK (schema_version >= 1),
    organization_id uuid NOT NULL,
    workspace_id    uuid,
    project_id      uuid,
    workflow_run_id uuid,
    task_id         uuid,
    execution_id    uuid,
    node_id         uuid,
    worker_id       uuid,
    fence           bigint CHECK (fence >= 0),
    source_type     text NOT NULL,
    source_id       text NOT NULL,
    correlation_id  uuid NOT NULL,
    causation_id    uuid,
    occurred_at     timestamptz NOT NULL,
    recorded_at     timestamptz NOT NULL DEFAULT now(),
    payload         jsonb NOT NULL,
    disposition     text NOT NULL DEFAULT 'accepted'
                    CHECK (disposition IN ('accepted', 'fenced', 'quarantined')),
    PRIMARY KEY (stream_id, seq)
);
CREATE INDEX platform_event_run_idx ON platform_event (workflow_run_id, recorded_at);
CREATE INDEX platform_event_execution_idx ON platform_event (execution_id, recorded_at);
CREATE INDEX platform_event_node_only_idx ON platform_event (node_id, recorded_at) WHERE workflow_run_id IS NULL;
CREATE INDEX platform_event_correlation_idx ON platform_event (correlation_id);

CREATE TABLE command (
    command_id         uuid PRIMARY KEY,
    idempotency_key    text NOT NULL UNIQUE,
    command_type       text NOT NULL CHECK (command_type IN
        ('DISPATCH_TASK', 'CANCEL_EXECUTION', 'STOP_WORKER', 'RESOLVE_APPROVAL', 'UPLOAD_ARTIFACT')),
    organization_id    uuid NOT NULL REFERENCES organization (id),
    node_id            uuid NOT NULL,
    workflow_run_id    uuid,
    agent_execution_id uuid,
    fence              bigint CHECK (fence >= 0),
    payload            jsonb NOT NULL,
    "authorization"    jsonb NOT NULL,  -- reserved word: always quote it
    correlation_id     uuid NOT NULL,
    causation_id       uuid,
    deadline           timestamptz NOT NULL,
    status             text NOT NULL DEFAULT 'pending'
                       CHECK (status IN ('pending', 'sent', 'delivered', 'expired')),
    created_at         timestamptz NOT NULL DEFAULT now(),
    sent_at            timestamptz,
    delivered_at       timestamptz,
    expired_at         timestamptz,
    CHECK (command_type <> 'DISPATCH_TASK' OR (agent_execution_id IS NOT NULL AND fence IS NOT NULL)),
    FOREIGN KEY (node_id, organization_id) REFERENCES execution_node (id, organization_id),
    -- the run and the execution belong to the command's organization; MATCH SIMPLE keeps NULL allowed
    FOREIGN KEY (workflow_run_id, organization_id) REFERENCES workflow_run (id, organization_id),
    FOREIGN KEY (agent_execution_id, organization_id) REFERENCES agent_execution (id, organization_id)
);
CREATE INDEX command_node_open_idx ON command (node_id, created_at) WHERE status IN ('pending', 'sent');
CREATE UNIQUE INDEX command_dispatch_key ON command (agent_execution_id, fence) WHERE command_type = 'DISPATCH_TASK';

-- ---------------------------------------------------------------------------------------------
-- 3.7 Evidence, secret, audit
-- ---------------------------------------------------------------------------------------------

CREATE TABLE evidence_artifact (
    id                 uuid PRIMARY KEY,
    organization_id    uuid NOT NULL,
    workspace_id       uuid NOT NULL,
    project_id         uuid NOT NULL,
    run_id             uuid NOT NULL REFERENCES workflow_run (id),
    task_id            uuid NOT NULL REFERENCES workflow_task (id),
    execution_id       uuid NOT NULL REFERENCES agent_execution (id),
    worker_instance_id uuid NOT NULL REFERENCES worker_instance (id),
    logical_path       text NOT NULL,
    media_type         text NOT NULL,
    size_bytes         bigint NOT NULL CHECK (size_bytes >= 0),
    sha256             text,           -- hash of the stored content; set when the upload is stored
    declared_sha256    text NOT NULL,  -- hash in EVIDENCE_CREATED
    status             text NOT NULL DEFAULT 'pending' CHECK (status IN ('pending', 'stored', 'failed')),
    created_stream_id  uuid NOT NULL,
    created_seq        bigint NOT NULL,
    upload_attempts    integer NOT NULL DEFAULT 0 CHECK (upload_attempts >= 0),
    failure            jsonb,
    created_at         timestamptz NOT NULL DEFAULT now(),
    stored_at          timestamptz,
    UNIQUE (worker_instance_id, logical_path),
    CHECK (status <> 'stored' OR (sha256 IS NOT NULL AND stored_at IS NOT NULL)),
    FOREIGN KEY (project_id, workspace_id, organization_id) REFERENCES project (id, workspace_id, organization_id),
    FOREIGN KEY (created_stream_id, created_seq) REFERENCES platform_event (stream_id, seq)
);
CREATE INDEX evidence_artifact_execution_idx ON evidence_artifact (execution_id);
CREATE INDEX evidence_artifact_run_idx ON evidence_artifact (run_id);
CREATE INDEX evidence_artifact_org_sha256_idx ON evidence_artifact (organization_id, sha256);

CREATE TABLE secret_ref (
    id              uuid PRIMARY KEY,
    organization_id uuid REFERENCES organization (id),  -- NULL: installation level
    project_id      uuid,
    purpose         text NOT NULL CHECK (purpose IN ('model_api_key', 'git_token')),
    provider        text NOT NULL,
    name            text NOT NULL,
    ciphertext      bytea NOT NULL,
    wrapped_dek     bytea NOT NULL,
    key_id          text NOT NULL,
    created_by      uuid NOT NULL REFERENCES app_user (id),
    created_at      timestamptz NOT NULL DEFAULT now(),
    rotated_at      timestamptz,
    last_used_at    timestamptz,
    disabled_at     timestamptz,
    -- project_id is required for git_token and empty for model_api_key; a project needs an organization
    CHECK ((purpose = 'git_token') = (project_id IS NOT NULL)),
    CHECK (project_id IS NULL OR organization_id IS NOT NULL),
    UNIQUE NULLS NOT DISTINCT (organization_id, provider, name),
    UNIQUE (id, project_id, purpose),
    FOREIGN KEY (project_id, organization_id) REFERENCES project (id, organization_id)
);

CREATE TABLE secret_fetch (
    agent_execution_id uuid NOT NULL REFERENCES agent_execution (id),
    fence              bigint NOT NULL CHECK (fence >= 0),
    secret_ref_id      uuid NOT NULL REFERENCES secret_ref (id),
    node_id            uuid NOT NULL REFERENCES execution_node (id),
    fetched_at         timestamptz NOT NULL DEFAULT now(),
    PRIMARY KEY (agent_execution_id, fence, secret_ref_id)
);

CREATE TABLE audit_record (
    id              uuid PRIMARY KEY,
    chain_seq       bigint NOT NULL UNIQUE CHECK (chain_seq >= 1),
    organization_id uuid,  -- NULL: installation level
    occurred_at     timestamptz NOT NULL DEFAULT now(),
    actor_type      text NOT NULL CHECK (actor_type IN ('user', 'system', 'node')),
    actor_id        uuid,
    action          text NOT NULL,
    target_type     text NOT NULL,
    target_id       text,
    outcome         text NOT NULL CHECK (outcome IN ('success', 'denied', 'error')),
    correlation_id  uuid,
    details         jsonb NOT NULL DEFAULT '{}',
    client_ip       inet,
    prev_hash       bytea NOT NULL CHECK (octet_length(prev_hash) = 32),
    hash            bytea NOT NULL CHECK (octet_length(hash) = 32)
);
CREATE INDEX audit_record_org_occurred_idx ON audit_record (organization_id, occurred_at);
CREATE INDEX audit_record_target_idx ON audit_record (target_type, target_id);

-- ---------------------------------------------------------------------------------------------
-- Cycles, closed after both tables exist
-- ---------------------------------------------------------------------------------------------

-- The git token of a project must belong to that project and have purpose git_token (SR-04).
ALTER TABLE project ADD CONSTRAINT project_repo_secret_fkey
    FOREIGN KEY (repo_secret_ref_id, id, repo_secret_purpose) REFERENCES secret_ref (id, project_id, purpose);
ALTER TABLE workflow_task ADD CONSTRAINT workflow_task_current_execution_fkey
    FOREIGN KEY (current_execution_id) REFERENCES agent_execution (id);
ALTER TABLE agent_execution ADD CONSTRAINT agent_execution_current_worker_fkey
    FOREIGN KEY (current_worker_id) REFERENCES worker_instance (id);

-- ---------------------------------------------------------------------------------------------
-- Seed: agent_framework (OQ-13 (a): all seven ids, only claude-code enabled)
-- ---------------------------------------------------------------------------------------------

INSERT INTO agent_framework (id, adapter_impl, display_name, enabled) VALUES
    ('claude-code',   'claude_code', 'Claude Code',   true),
    ('codex',         'acp',         'Codex',         false),
    ('custom',        'acp',         'Custom',        false),
    ('native',        NULL,          'Native',        false),
    ('langgraph',     NULL,          'LangGraph',     false),
    ('crewai',        NULL,          'CrewAI',        false),
    ('openai-agents', NULL,          'OpenAI Agents', false);

-- ---------------------------------------------------------------------------------------------
-- Immutability (07 section 5). The trigger error is SQLSTATE 23001 (restrict_violation).
-- The break-glass exception of 08 section 12a is not here; it arrives in its own later migration.
-- ---------------------------------------------------------------------------------------------

CREATE FUNCTION wb_forbid_mutation() RETURNS trigger
    LANGUAGE plpgsql SET search_path = pg_catalog AS
$$
BEGIN
    RAISE EXCEPTION '% on % is not allowed: the table is append-only', TG_OP, TG_TABLE_NAME
        USING ERRCODE = 'restrict_violation';
END
$$;

-- agent_definition and workflow_definition: versions are immutable; only archived_at may change.
CREATE FUNCTION wb_definition_archive_only() RETURNS trigger
    LANGUAGE plpgsql SET search_path = pg_catalog AS
$$
BEGIN
    IF TG_OP = 'UPDATE' AND to_jsonb(NEW) - 'archived_at' = to_jsonb(OLD) - 'archived_at' THEN
        RETURN NEW;
    END IF;
    RAISE EXCEPTION '% on % is not allowed: only archived_at may change', TG_OP, TG_TABLE_NAME
        USING ERRCODE = 'restrict_violation';
END
$$;

-- agent_execution: the snapshot link and its copied credential mode are set once (08 section 2, D24).
CREATE FUNCTION wb_execution_snapshot_set_once() RETURNS trigger
    LANGUAGE plpgsql SET search_path = pg_catalog AS
$$
BEGIN
    IF OLD.policy_snapshot_id IS NOT NULL
       AND (NEW.policy_snapshot_id IS DISTINCT FROM OLD.policy_snapshot_id
            OR NEW.credential_mode IS DISTINCT FROM OLD.credential_mode) THEN
        RAISE EXCEPTION 'UPDATE on % is not allowed: policy_snapshot_id and credential_mode are set once', TG_TABLE_NAME
            USING ERRCODE = 'restrict_violation';
    END IF;
    RETURN NEW;
END
$$;

CREATE TRIGGER agent_execution_snapshot_set_once BEFORE UPDATE OF policy_snapshot_id, credential_mode ON agent_execution
    FOR EACH ROW EXECUTE FUNCTION wb_execution_snapshot_set_once();

CREATE TRIGGER platform_event_immutable BEFORE UPDATE OR DELETE ON platform_event
    FOR EACH ROW EXECUTE FUNCTION wb_forbid_mutation();
CREATE TRIGGER platform_event_no_truncate BEFORE TRUNCATE ON platform_event
    FOR EACH STATEMENT EXECUTE FUNCTION wb_forbid_mutation();
CREATE TRIGGER audit_record_immutable BEFORE UPDATE OR DELETE ON audit_record
    FOR EACH ROW EXECUTE FUNCTION wb_forbid_mutation();
CREATE TRIGGER audit_record_no_truncate BEFORE TRUNCATE ON audit_record
    FOR EACH STATEMENT EXECUTE FUNCTION wb_forbid_mutation();
CREATE TRIGGER execution_policy_snapshot_immutable BEFORE UPDATE OR DELETE ON execution_policy_snapshot
    FOR EACH ROW EXECUTE FUNCTION wb_forbid_mutation();
CREATE TRIGGER execution_policy_snapshot_no_truncate BEFORE TRUNCATE ON execution_policy_snapshot
    FOR EACH STATEMENT EXECUTE FUNCTION wb_forbid_mutation();

CREATE TRIGGER agent_definition_archive_only BEFORE UPDATE OR DELETE ON agent_definition
    FOR EACH ROW EXECUTE FUNCTION wb_definition_archive_only();
CREATE TRIGGER agent_definition_no_truncate BEFORE TRUNCATE ON agent_definition
    FOR EACH STATEMENT EXECUTE FUNCTION wb_forbid_mutation();
CREATE TRIGGER workflow_definition_archive_only BEFORE UPDATE OR DELETE ON workflow_definition
    FOR EACH ROW EXECUTE FUNCTION wb_definition_archive_only();
CREATE TRIGGER workflow_definition_no_truncate BEFORE TRUNCATE ON workflow_definition
    FOR EACH STATEMENT EXECUTE FUNCTION wb_forbid_mutation();

-- ---------------------------------------------------------------------------------------------
-- Grants (07 section 5): the application role gets DML only, no DDL, owns nothing.
-- One statement per group; no GRANT ... ON ALL TABLES (schema_migration must stay read-only).
-- ---------------------------------------------------------------------------------------------

REVOKE CREATE ON SCHEMA public FROM PUBLIC;
DO $$
BEGIN
    EXECUTE format('REVOKE TEMPORARY ON DATABASE %I FROM PUBLIC', current_database());
END
$$;
GRANT USAGE ON SCHEMA public TO wb_app;

GRANT SELECT, INSERT, UPDATE, DELETE ON
    organization, workspace, project, app_user, user_session, membership,
    execution_node, node_capability, enrollment_token, pki_ca, node_project_consent,
    agent_framework,
    workflow_run, workflow_task, workflow_timer, approval,
    worker_instance,
    event_stream, command,
    evidence_artifact, secret_ref, secret_fetch
    TO wb_app;

-- Definitions are versioned: no DELETE (the trigger refuses it too).
GRANT SELECT, INSERT, UPDATE ON agent_definition, workflow_definition TO wb_app;

-- agent_execution: no DELETE. The set-once trigger (D24) only sees UPDATE, so DELETE plus INSERT of the
-- same id would bind the execution to another snapshot.
GRANT SELECT, INSERT, UPDATE ON agent_execution TO wb_app;

-- Append-only tables.
GRANT SELECT, INSERT ON platform_event, audit_record, execution_policy_snapshot TO wb_app;

GRANT SELECT ON schema_migration TO wb_app;

-- ---------------------------------------------------------------------------------------------
-- Closing check (D19): prove the end state instead of trusting that each REVOKE worked (a REVOKE
-- that changes nothing is only a WARNING). Any failure rolls the whole migration back.
-- ---------------------------------------------------------------------------------------------

DO $$
DECLARE
    found text;
BEGIN
    -- Any schema, not only public: a schema named like the role ("$user" is first in search_path)
    -- would shadow unqualified table names.
    SELECT string_agg(n.nspname, ', ' ORDER BY n.nspname) INTO found
    FROM pg_namespace n
    WHERE n.nspname NOT LIKE 'pg\_%' AND n.nspname <> 'information_schema'
      AND has_schema_privilege('wb_app', n.oid, 'CREATE');
    IF found IS NOT NULL THEN
        RAISE EXCEPTION 'wb_app has CREATE on schema % (DDL path, search_path shadowing): revoke it', found;
    END IF;
    IF has_database_privilege('wb_app', current_database(), 'CREATE') THEN
        RAISE EXCEPTION 'wb_app has CREATE on database %: revoke it', current_database();
    END IF;
    IF has_database_privilege('wb_app', current_database(), 'TEMPORARY') THEN
        RAISE EXCEPTION 'wb_app has TEMPORARY on database %: revoke it', current_database();
    END IF;
    IF EXISTS (SELECT 1 FROM pg_auth_members WHERE member = 'wb_app'::regrole) THEN
        RAISE EXCEPTION 'wb_app is a member of a role (for example wb_owner or pg_write_all_data): remove the membership';
    END IF;
    IF EXISTS (SELECT 1 FROM pg_class WHERE relowner = 'wb_app'::regrole)
       OR EXISTS (SELECT 1 FROM pg_namespace WHERE nspowner = 'wb_app'::regrole)
       OR EXISTS (SELECT 1 FROM pg_database WHERE datdba = 'wb_app'::regrole) THEN
        RAISE EXCEPTION 'wb_app owns a relation, a schema or a database: ownership must stay with the owner role';
    END IF;
    IF EXISTS (
        SELECT 1
        FROM unnest(ARRAY['platform_event', 'audit_record', 'execution_policy_snapshot', 'schema_migration']) AS t(name)
        CROSS JOIN unnest(ARRAY['UPDATE', 'DELETE', 'TRUNCATE']) AS p(priv)
        WHERE has_table_privilege('wb_app', format('public.%I', t.name), p.priv)
    ) THEN
        RAISE EXCEPTION 'wb_app can UPDATE, DELETE or TRUNCATE an append-only or tracking table';
    END IF;
    -- Column-level grants do not show in has_table_privilege; has_any_column_privilege sees both levels.
    IF EXISTS (
        SELECT 1
        FROM unnest(ARRAY['platform_event', 'audit_record', 'execution_policy_snapshot', 'schema_migration']) AS t(name)
        WHERE has_any_column_privilege('wb_app', format('public.%I', t.name), 'UPDATE')
    ) THEN
        RAISE EXCEPTION 'wb_app has UPDATE (table or column level) on an append-only or tracking table';
    END IF;
    IF has_any_column_privilege('wb_app', 'public.schema_migration', 'INSERT') THEN
        RAISE EXCEPTION 'wb_app has INSERT (table or column level) on schema_migration';
    END IF;
    IF has_table_privilege('wb_app', 'public.agent_execution', 'DELETE') THEN
        RAISE EXCEPTION 'wb_app has DELETE on agent_execution: the snapshot set-once trigger does not see DELETE plus INSERT';
    END IF;
    SELECT string_agg(DISTINCT a.privilege_type, ', ') INTO found
    FROM pg_default_acl d CROSS JOIN LATERAL aclexplode(d.defaclacl) a
    WHERE a.grantee = 'wb_app'::regrole;
    IF found IS NOT NULL THEN
        RAISE EXCEPTION 'wb_app is granted % by a default ACL (ALTER DEFAULT PRIVILEGES): remove the entry', found;
    END IF;
    SELECT string_agg(DISTINCT a.privilege_type, ', ') INTO found
    FROM pg_parameter_acl p CROSS JOIN LATERAL aclexplode(p.paracl) a
    WHERE a.grantee = 'wb_app'::regrole;
    IF found IS NOT NULL THEN
        RAISE EXCEPTION 'wb_app is granted % on a configuration parameter (for example session_replication_role): revoke it', found;
    END IF;
    -- TRIGGER and REFERENCES are DDL-like paths too (not in the grants; checked here, not only trusted).
    IF EXISTS (
        SELECT 1
        FROM pg_class c
        JOIN pg_namespace n ON n.oid = c.relnamespace
        CROSS JOIN unnest(ARRAY['TRUNCATE', 'TRIGGER', 'REFERENCES']) AS p(priv)
        WHERE n.nspname = 'public' AND c.relkind IN ('r', 'p')
          AND has_table_privilege('wb_app', c.oid, p.priv)
    ) THEN
        RAISE EXCEPTION 'wb_app has TRUNCATE, TRIGGER or REFERENCES on a table of schema public';
    END IF;
    IF NOT EXISTS (
        SELECT 1 FROM pg_database
        WHERE datname = current_database() AND pg_has_role(current_user, datdba, 'MEMBER')
    ) THEN
        RAISE EXCEPTION 'the migration role % does not own database %', current_user, current_database();
    END IF;
    -- PostgreSQL 15 and newer: public is owned by pg_database_owner, so test membership, not equality.
    IF NOT EXISTS (
        SELECT 1 FROM pg_namespace
        WHERE nspname = 'public' AND pg_has_role(current_user, nspowner, 'MEMBER')
    ) THEN
        RAISE EXCEPTION 'the migration role % has no ownership of schema public', current_user;
    END IF;
END
$$;
