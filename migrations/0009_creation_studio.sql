
INSERT INTO permissions(name) VALUES ('studio.review'),('studio.configure'),('studio.credentials'),('studio.allowances'),('studio.finance');
INSERT INTO role_permissions SELECT r.id,p.id FROM roles r CROSS JOIN permissions p
WHERE r.name='Super Admin' AND p.name LIKE 'studio.%';

CREATE TABLE studio_settings (
    singleton boolean PRIMARY KEY DEFAULT true CHECK (singleton),
    revision bigint NOT NULL DEFAULT 1,
    enabled boolean NOT NULL DEFAULT true,
    professional boolean NOT NULL DEFAULT true,
    catalog boolean NOT NULL DEFAULT true,
    uploaded_models boolean NOT NULL DEFAULT true,
    free_allowance integer NOT NULL DEFAULT 1 CHECK (free_allowance BETWEEN 0 AND 1000),
    recurrence text NOT NULL DEFAULT 'once' CHECK (recurrence IN ('once','day','week','month','year')),
    projects_limit integer NOT NULL DEFAULT 25 CHECK (projects_limit BETWEEN 1 AND 200),
    versions_limit integer NOT NULL DEFAULT 25 CHECK (versions_limit BETWEEN 1 AND 100),
    storage_bytes bigint NOT NULL DEFAULT 104857600 CHECK (storage_bytes BETWEEN 12582912 AND 1073741824),
    retention_days integer NOT NULL DEFAULT 90 CHECK (retention_days BETWEEN 1 AND 3650),
    queue_limit integer NOT NULL DEFAULT 20 CHECK (queue_limit BETWEEN 1 AND 100),
    concurrency integer NOT NULL DEFAULT 1 CHECK (concurrency BETWEEN 1 AND 8),
    project_generations integer NOT NULL DEFAULT 10 CHECK (project_generations BETWEEN 1 AND 100),
    conversations_per_day integer NOT NULL DEFAULT 10 CHECK (conversations_per_day BETWEEN 1 AND 100),
    assistant_name text NOT NULL DEFAULT 'Ravan3D design assistant',
    welcome text NOT NULL DEFAULT 'Describe what you want to make or upload a reference image.',
    instructions text NOT NULL DEFAULT 'Ask about missing functional requirements and respond in the customer''s language.',
    customer_email boolean NOT NULL DEFAULT true,
    failure_email boolean NOT NULL DEFAULT false,
    admin_email text,
    pricing_visibility text NOT NULL DEFAULT 'basic' CHECK (pricing_visibility IN ('total','basic','detailed'))
);
INSERT INTO studio_settings DEFAULT VALUES;
CREATE TABLE studio_settings_history (
    revision bigint PRIMARY KEY, settings jsonb NOT NULL, changed_by uuid REFERENCES users(id),
    changed_at timestamptz NOT NULL DEFAULT now()
);
CREATE TABLE studio_providers (
    name text PRIMARY KEY CHECK (name IN ('openai','tripo')),
    enabled boolean NOT NULL DEFAULT false,
    model text NOT NULL,
    timeout_seconds integer NOT NULL DEFAULT 30 CHECK (timeout_seconds BETWEEN 5 AND 90),
    retry_limit integer NOT NULL DEFAULT 8 CHECK (retry_limit BETWEEN 1 AND 24),
    daily_micros bigint NOT NULL DEFAULT 0 CHECK (daily_micros BETWEEN 0 AND 1000000000000),
    monthly_micros bigint NOT NULL DEFAULT 0 CHECK (monthly_micros BETWEEN 0 AND 1000000000000),
    customer_daily_micros bigint NOT NULL DEFAULT 0 CHECK (customer_daily_micros BETWEEN 0 AND 1000000000000),
    reserve_micros bigint NOT NULL DEFAULT 0 CHECK (reserve_micros BETWEEN 0 AND 10000000000),
    credential_version bigint,
    input_micros_per_million bigint NOT NULL DEFAULT 0 CHECK (input_micros_per_million BETWEEN 0 AND 10000000000),
    output_micros_per_million bigint NOT NULL DEFAULT 0 CHECK (output_micros_per_million BETWEEN 0 AND 10000000000),
    text_enabled boolean NOT NULL DEFAULT true,
    image_enabled boolean NOT NULL DEFAULT true,
    multiview_enabled boolean NOT NULL DEFAULT true
);
INSERT INTO studio_providers(name,model) VALUES ('openai','gpt-5-mini'),('tripo','v3.5-20261108');
CREATE TABLE studio_credentials (
    provider text NOT NULL REFERENCES studio_providers(name),
    version bigint GENERATED ALWAYS AS IDENTITY,
    nonce bytea NOT NULL CHECK (octet_length(nonce)=12),
    sealed bytea NOT NULL,
    created_at timestamptz NOT NULL DEFAULT now(),
    PRIMARY KEY(provider,version)
);
ALTER TABLE studio_providers ADD FOREIGN KEY(name,credential_version) REFERENCES studio_credentials(provider,version);

CREATE TABLE studio_customer_overrides (
    user_id uuid PRIMARY KEY REFERENCES users(id),
    free_allowance integer CHECK (free_allowance BETWEEN 0 AND 1000),
    daily_micros bigint CHECK (daily_micros BETWEEN 0 AND 1000000000000),
    suspended boolean NOT NULL DEFAULT false,
    reason text NOT NULL,
    updated_at timestamptz NOT NULL DEFAULT now()
);
CREATE TABLE studio_credit_grants (
    id uuid PRIMARY KEY, user_id uuid NOT NULL REFERENCES users(id), actor uuid NOT NULL REFERENCES users(id),
    amount integer NOT NULL CHECK (amount BETWEEN 1 AND 1000),
    reason text NOT NULL, expires_at timestamptz, created_at timestamptz NOT NULL DEFAULT now()
);
CREATE INDEX studio_grants_customer ON studio_credit_grants(user_id,created_at);
CREATE TABLE studio_projects (
    id uuid PRIMARY KEY, user_id uuid NOT NULL REFERENCES users(id), title text NOT NULL,
    method text NOT NULL CHECK (method IN ('text','image','multiview','upload','catalog','professional')),
    state text NOT NULL DEFAULT 'draft' CHECK (state IN ('draft','archived','deleted')),
    catalog_product uuid REFERENCES catalog_products(id), catalog_variant uuid REFERENCES catalog_product_variants(id),
    catalog_snapshot jsonb, specification jsonb NOT NULL DEFAULT '{}', revision bigint NOT NULL DEFAULT 1,
    summary text NOT NULL DEFAULT '', active_version uuid, copied_from uuid REFERENCES studio_projects(id),
    created_at timestamptz NOT NULL DEFAULT now(), updated_at timestamptz NOT NULL DEFAULT now(), UNIQUE(id,user_id)
);
CREATE INDEX studio_projects_customer ON studio_projects(user_id,updated_at DESC,id);
CREATE TABLE studio_messages (
    id uuid PRIMARY KEY, project_id uuid NOT NULL REFERENCES studio_projects(id),
    role text NOT NULL CHECK (role IN ('customer','assistant','staff')), body text NOT NULL,
    created_at timestamptz NOT NULL DEFAULT now()
);
CREATE INDEX studio_messages_project ON studio_messages(project_id,created_at DESC,id);
CREATE TABLE studio_files (
    id uuid PRIMARY KEY, project_id uuid NOT NULL REFERENCES studio_projects(id),
    kind text NOT NULL CHECK (kind IN ('reference','uploaded','generated','design')),
    name text NOT NULL, mime text NOT NULL,
    contents bytea NOT NULL CHECK (octet_length(contents) BETWEEN 1 AND 12582912),
    created_at timestamptz NOT NULL DEFAULT now(), UNIQUE(project_id,id)
);
CREATE INDEX studio_files_project ON studio_files(project_id);
CREATE TABLE studio_usage (
    id uuid PRIMARY KEY, user_id uuid NOT NULL REFERENCES users(id),
    project_id uuid NOT NULL REFERENCES studio_projects(id), provider text NOT NULL REFERENCES studio_providers(name),
    operation text NOT NULL, model text NOT NULL, credential_version bigint NOT NULL,
    quote_micros bigint NOT NULL CHECK (quote_micros > 0), accounted_micros bigint CHECK (accounted_micros >= 0),
    status text NOT NULL DEFAULT 'reserved' CHECK (status IN ('reserved','accounted','released','uncertain')),
    input_tokens bigint CHECK (input_tokens >= 0), output_tokens bigint CHECK (output_tokens >= 0),
    input_rate bigint NOT NULL, output_rate bigint NOT NULL,
    provider_credits text, provider_cost text, provider_currency text,
    created_at timestamptz NOT NULL DEFAULT now(), settled_at timestamptz,
    FOREIGN KEY(provider,credential_version) REFERENCES studio_credentials(provider,version)
);
CREATE INDEX studio_usage_provider ON studio_usage(provider,created_at);
CREATE INDEX studio_usage_customer ON studio_usage(user_id,created_at);
CREATE UNIQUE INDEX studio_active_conversation ON studio_usage(project_id) WHERE operation='conversation' AND status='reserved';
CREATE TABLE studio_jobs (
    id uuid PRIMARY KEY, project_id uuid NOT NULL REFERENCES studio_projects(id), user_id uuid NOT NULL REFERENCES users(id),
    operation text NOT NULL CHECK (operation IN ('text','image','multiview')),
    usage_id uuid NOT NULL UNIQUE REFERENCES studio_usage(id), grant_id uuid REFERENCES studio_credit_grants(id),
    credit_state text NOT NULL DEFAULT 'reserved' CHECK (credit_state IN ('reserved','spent','released')),
    dedupe bytea NOT NULL, snapshot jsonb NOT NULL,
    status text NOT NULL DEFAULT 'queued' CHECK (status IN
      ('queued','submitting','submitted','generating','processing','review','approved','rejected','failed','cancelled','reconcile')),
    provider_task uuid UNIQUE, progress integer NOT NULL DEFAULT 0 CHECK (progress BETWEEN 0 AND 100),
    failures integer NOT NULL DEFAULT 0, polls integer NOT NULL DEFAULT 0, details text,
    next_at timestamptz NOT NULL DEFAULT now(), lease_until timestamptz, lease_token uuid,
    created_at timestamptz NOT NULL DEFAULT now(), updated_at timestamptz NOT NULL DEFAULT now(),
    UNIQUE(project_id,id), FOREIGN KEY(project_id,user_id) REFERENCES studio_projects(id,user_id)
);
CREATE INDEX studio_jobs_worker ON studio_jobs(next_at,created_at)
 WHERE status IN ('queued','submitting','submitted','generating','processing');
CREATE INDEX studio_jobs_customer ON studio_jobs(user_id,created_at);
CREATE INDEX studio_jobs_fingerprint ON studio_jobs(project_id,dedupe);
CREATE TABLE studio_credit_events (
    id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY, job_id uuid NOT NULL REFERENCES studio_jobs(id),
    action text NOT NULL CHECK (action IN ('reserve','spend','release')),
    actor uuid REFERENCES users(id), reason text, created_at timestamptz NOT NULL DEFAULT now(), UNIQUE(job_id,action)
);
CREATE TABLE studio_versions (
    id uuid PRIMARY KEY, project_id uuid NOT NULL REFERENCES studio_projects(id), file_id uuid NOT NULL,
    parent_id uuid, job_id uuid UNIQUE, snapshot jsonb NOT NULL, geometry jsonb,
    created_at timestamptz NOT NULL DEFAULT now(),
    FOREIGN KEY(project_id,file_id) REFERENCES studio_files(project_id,id),
    FOREIGN KEY(project_id,job_id) REFERENCES studio_jobs(project_id,id),
    UNIQUE(project_id,id), FOREIGN KEY(project_id,parent_id) REFERENCES studio_versions(project_id,id)
);
ALTER TABLE studio_projects ADD FOREIGN KEY(id,active_version) REFERENCES studio_versions(project_id,id);
CREATE TABLE studio_reviews (
    id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY, version_id uuid NOT NULL REFERENCES studio_versions(id),
    actor uuid NOT NULL REFERENCES users(id), decision text NOT NULL CHECK (decision IN ('approved','rejected','changes')),
    note text NOT NULL, created_at timestamptz NOT NULL DEFAULT now()
);
CREATE INDEX studio_version_reviews ON studio_reviews(version_id,id DESC);
CREATE TABLE studio_service_requests (
    id uuid PRIMARY KEY, project_id uuid NOT NULL REFERENCES studio_projects(id),
    kind text NOT NULL CHECK (kind IN ('professional','manufacturing')),
    state text NOT NULL DEFAULT 'requested' CHECK (state IN ('requested','assigned','quoted','accepted','declined','changes')),
    assigned_to uuid REFERENCES users(id), private_note text, version_id uuid,
    specification jsonb NOT NULL, created_at timestamptz NOT NULL DEFAULT now(),
    FOREIGN KEY(project_id,version_id) REFERENCES studio_versions(project_id,id)
);
CREATE UNIQUE INDEX studio_open_service ON studio_service_requests(project_id,kind)
 WHERE state IN ('requested','assigned','quoted','changes');
CREATE TABLE studio_quotes (
    id uuid PRIMARY KEY, request_id uuid NOT NULL REFERENCES studio_service_requests(id),
    actor uuid NOT NULL REFERENCES users(id), snapshot jsonb NOT NULL,
    amount_cents bigint NOT NULL CHECK (amount_cents BETWEEN 0 AND 100000000), note text NOT NULL,
    expires_at timestamptz NOT NULL, created_at timestamptz NOT NULL DEFAULT now()
);
CREATE TABLE studio_quote_decisions (
    quote_id uuid PRIMARY KEY REFERENCES studio_quotes(id),
    decision text NOT NULL CHECK (decision IN ('accepted','declined','changes')),
    decided_at timestamptz NOT NULL DEFAULT now()
);
CREATE TABLE studio_notifications (
    id uuid PRIMARY KEY, user_id uuid NOT NULL REFERENCES users(id), project_id uuid REFERENCES studio_projects(id),
    event text NOT NULL, event_key text NOT NULL, body text NOT NULL,
    read_at timestamptz, created_at timestamptz NOT NULL DEFAULT now(), UNIQUE(user_id,event_key)
);
CREATE INDEX studio_notifications_customer ON studio_notifications(user_id,created_at DESC);
CREATE TABLE studio_safety (
    id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY, project_id uuid NOT NULL REFERENCES studio_projects(id),
    stage text NOT NULL, outcome text NOT NULL, created_at timestamptz NOT NULL DEFAULT now()
);
ALTER TABLE catalog_customization_rules ADD COLUMN studio_enabled boolean NOT NULL DEFAULT false;
