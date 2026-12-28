ALTER TABLE studio_jobs DROP CONSTRAINT studio_jobs_operation_check;
ALTER TABLE studio_jobs ADD CHECK
    (operation IN ('text','image','multiview','retopology','texturing','format_conversion','smart_uv','print_check'));

ALTER TABLE studio_jobs DROP CONSTRAINT studio_jobs_status_check;
ALTER TABLE studio_jobs ADD CHECK (status IN
    ('queued','submitting','submitted','generating','processing','review','approved','rejected','failed','cancelled','reconcile','completed'));

ALTER TABLE studio_providers ADD COLUMN print_check_enabled boolean NOT NULL DEFAULT false;

CREATE TABLE studio_print_checks (
    job_id uuid PRIMARY KEY,
    project_id uuid NOT NULL,
    version_id uuid NOT NULL,
    longest_side_mm integer NOT NULL CHECK (longest_side_mm BETWEEN 1 AND 10000),
    watertight boolean NOT NULL,
    non_manifold integer NOT NULL CHECK (non_manifold >= 0),
    thinwall_ratio double precision,
    created_at timestamptz NOT NULL DEFAULT now(),
    CHECK (CASE WHEN watertight THEN thinwall_ratio BETWEEN 0 AND 1 AND thinwall_ratio IS NOT NULL
                ELSE thinwall_ratio IS NULL END),
    FOREIGN KEY (project_id,job_id) REFERENCES studio_jobs(project_id,id),
    FOREIGN KEY (project_id,version_id) REFERENCES studio_versions(project_id,id) ON DELETE CASCADE
);
CREATE INDEX studio_print_checks_version ON studio_print_checks(project_id,version_id,created_at DESC);
