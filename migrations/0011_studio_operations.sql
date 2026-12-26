CREATE TABLE studio_operational_alerts (
    id uuid PRIMARY KEY,
    event_key text NOT NULL UNIQUE,
    category text NOT NULL,
    body text NOT NULL,
    project_id uuid REFERENCES studio_projects(id),
    created_at timestamptz NOT NULL DEFAULT now(),
    acknowledged_at timestamptz,
    acknowledged_by uuid REFERENCES users(id)
);
CREATE INDEX studio_alerts_pending ON studio_operational_alerts(created_at DESC) WHERE acknowledged_at IS NULL;

CREATE TABLE studio_request_limits (
    source_digest bytea NOT NULL,
    bucket timestamptz NOT NULL,
    category text NOT NULL,
    requests integer NOT NULL DEFAULT 1 CHECK (requests > 0),
    PRIMARY KEY(source_digest,bucket,category)
);
CREATE INDEX studio_request_limits_expiry ON studio_request_limits(bucket);
