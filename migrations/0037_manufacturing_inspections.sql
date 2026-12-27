ALTER TABLE manufacturing_assignments ADD COLUMN inspection_cycle bigint NOT NULL DEFAULT 0;

INSERT INTO permissions(name) VALUES ('manufacturing.quality.inspect');
INSERT INTO role_permissions SELECT r.id,p.id FROM roles r CROSS JOIN permissions p
WHERE r.name='Super Admin' AND p.name='manufacturing.quality.inspect';

CREATE TABLE manufacturing_inspections (
    id uuid PRIMARY KEY,
    assignment_id uuid NOT NULL REFERENCES manufacturing_assignments(id),
    inspection_cycle bigint NOT NULL,
    source text NOT NULL CHECK (source IN ('staff','partner')),
    decision text NOT NULL CHECK (decision IN ('pass','rework')),
    notes text NOT NULL CHECK (length(notes)>0),
    weight_g integer CHECK (weight_g BETWEEN 1 AND 1000000),
    actor uuid NOT NULL REFERENCES users(id),
    created_at timestamptz NOT NULL DEFAULT clock_timestamp()
);
CREATE INDEX manufacturing_inspections_assignment ON manufacturing_inspections(assignment_id,inspection_cycle,created_at DESC);

CREATE TABLE manufacturing_inspection_photos (
    id uuid PRIMARY KEY,
    inspection_id uuid NOT NULL REFERENCES manufacturing_inspections(id),
    contents bytea NOT NULL CHECK (octet_length(contents) BETWEEN 1 AND 2097152),
    original_digest bytea NOT NULL CHECK (octet_length(original_digest)=32),
    actor uuid NOT NULL REFERENCES users(id),
    created_at timestamptz NOT NULL DEFAULT clock_timestamp()
);
CREATE INDEX manufacturing_inspection_photos_inspection ON manufacturing_inspection_photos(inspection_id);

ALTER TABLE manufacturing_workflow ADD COLUMN require_inspection boolean NOT NULL DEFAULT false;
