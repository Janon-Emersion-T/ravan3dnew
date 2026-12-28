ALTER TABLE studio_service_requests ADD UNIQUE (id,project_id);

CREATE TABLE studio_design_revisions (
    id uuid PRIMARY KEY,
    request_id uuid NOT NULL,
    project_id uuid NOT NULL,
    version_id uuid NOT NULL,
    number integer NOT NULL CHECK (number BETWEEN 1 AND 50),
    note text NOT NULL CHECK (char_length(note) BETWEEN 1 AND 1200),
    final_candidate boolean NOT NULL,
    published_by uuid NOT NULL REFERENCES users(id),
    created_at timestamptz NOT NULL DEFAULT now(),
    UNIQUE (request_id,number),
    UNIQUE (request_id,id),
    FOREIGN KEY (request_id,project_id) REFERENCES studio_service_requests(id,project_id),
    FOREIGN KEY (project_id,version_id) REFERENCES studio_versions(project_id,id)
);
CREATE INDEX studio_design_revision_version ON studio_design_revisions(version_id);

CREATE TABLE studio_design_revision_decisions (
    revision_id uuid PRIMARY KEY REFERENCES studio_design_revisions(id),
    actor uuid NOT NULL REFERENCES users(id),
    decision text NOT NULL CHECK (decision IN ('approved','changes','rejected')),
    feedback text NOT NULL CHECK (char_length(feedback)<=1200),
    decided_at timestamptz NOT NULL DEFAULT now()
);

CREATE TABLE studio_design_completions (
    request_id uuid PRIMARY KEY REFERENCES studio_service_requests(id),
    revision_id uuid NOT NULL,
    completed_by uuid NOT NULL REFERENCES users(id),
    completed_at timestamptz NOT NULL DEFAULT now(),
    manufacturing_request_id uuid UNIQUE REFERENCES studio_service_requests(id),
    FOREIGN KEY (request_id,revision_id) REFERENCES studio_design_revisions(request_id,id)
);

CREATE OR REPLACE VIEW studio_removable_versions AS
SELECT v.id
FROM studio_versions v JOIN studio_projects p ON p.id=v.project_id
WHERE p.active_version IS DISTINCT FROM v.id AND v.job_id IS NULL
  AND NOT EXISTS (SELECT 1 FROM studio_versions child WHERE child.project_id=v.project_id AND child.parent_id=v.id)
  AND NOT EXISTS (SELECT 1 FROM studio_reviews r WHERE r.version_id=v.id)
  AND NOT EXISTS (SELECT 1 FROM studio_service_requests s WHERE s.project_id=v.project_id AND s.version_id=v.id)
  AND NOT EXISTS (SELECT 1 FROM commerce_order_lines o WHERE o.studio_version_id=v.id)
  AND NOT EXISTS (SELECT 1 FROM studio_digital_policies d WHERE d.version_id=v.id)
  AND NOT EXISTS (SELECT 1 FROM studio_design_revisions r WHERE r.version_id=v.id);
