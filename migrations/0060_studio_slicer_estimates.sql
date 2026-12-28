CREATE TABLE studio_slicer_profiles (
    id uuid PRIMARY KEY,
    name text NOT NULL CHECK (length(name) BETWEEN 1 AND 80),
    revision integer NOT NULL DEFAULT 1 CHECK (revision > 0),
    enabled boolean NOT NULL DEFAULT false,
    parameters jsonb NOT NULL CHECK (jsonb_typeof(parameters)='object'),
    actor uuid NOT NULL REFERENCES users(id)
);

CREATE TABLE studio_slice_jobs (
    id uuid PRIMARY KEY,
    project_id uuid NOT NULL,
    version_id uuid NOT NULL,
    profile_id uuid NOT NULL REFERENCES studio_slicer_profiles(id),
    profile_revision integer NOT NULL,
    profile_name text NOT NULL,
    profile_parameters jsonb NOT NULL,
    actor uuid NOT NULL REFERENCES users(id),
    status text NOT NULL DEFAULT 'queued' CHECK (status IN ('queued','running','complete','failed')),
    seconds integer CHECK (seconds > 0),
    material_mg integer CHECK (material_mg > 0),
    created_at timestamptz NOT NULL DEFAULT now(),
    started_at timestamptz,
    finished_at timestamptz,
    CHECK ((status='complete' AND seconds IS NOT NULL AND material_mg IS NOT NULL)
        OR (status<>'complete' AND seconds IS NULL AND material_mg IS NULL)),
    FOREIGN KEY (project_id,version_id) REFERENCES studio_versions(project_id,id) ON DELETE CASCADE
);
CREATE UNIQUE INDEX studio_slice_jobs_active_version ON studio_slice_jobs(version_id) WHERE status IN ('queued','running');
CREATE INDEX studio_slice_jobs_project ON studio_slice_jobs(project_id,created_at DESC);
CREATE INDEX studio_slice_jobs_queue ON studio_slice_jobs(created_at,id) WHERE status='queued';
