INSERT INTO permissions(name) VALUES ('manufacturing.workflow.manage');
INSERT INTO role_permissions SELECT r.id,p.id FROM roles r CROSS JOIN permissions p
WHERE r.name='Super Admin' AND p.name='manufacturing.workflow.manage';

CREATE TABLE manufacturing_workflow (
    singleton boolean PRIMARY KEY DEFAULT true CHECK (singleton),
    revision bigint NOT NULL DEFAULT 1,
    preparation boolean NOT NULL DEFAULT false,
    post_processing boolean NOT NULL DEFAULT false,
    packaging boolean NOT NULL DEFAULT false,
    partner_progress boolean NOT NULL DEFAULT true
);
INSERT INTO manufacturing_workflow DEFAULT VALUES;

ALTER TABLE manufacturing_assignments DROP CONSTRAINT manufacturing_assignments_state_check;
ALTER TABLE manufacturing_assignments ADD CHECK (state IN ('issued','accepted','preparation','printing',
    'post_processing','quality_check','rework','packaging','ready','completed','rejected','cancelled'));
ALTER TABLE manufacturing_assignments ADD COLUMN estimated_completion timestamptz;
ALTER TABLE manufacturing_assignments ADD COLUMN progress_revision bigint NOT NULL DEFAULT 1;
ALTER TABLE manufacturing_assignment_events ADD COLUMN estimated_completion timestamptz;

CREATE FUNCTION manufacturing_available_stages(current_state text, partner_view boolean) RETURNS text[]
LANGUAGE sql STABLE AS $$
    SELECT CASE
        WHEN partner_view AND NOT w.partner_progress THEN ARRAY[]::text[]
        ELSE array_remove(CASE current_state
            WHEN 'issued' THEN CASE WHEN partner_view THEN ARRAY[]::text[] ELSE ARRAY['accepted','rejected','cancelled'] END
            WHEN 'accepted' THEN ARRAY[CASE WHEN w.preparation THEN 'preparation' ELSE 'printing' END, cancellation]
            WHEN 'preparation' THEN ARRAY['printing',cancellation]
            WHEN 'printing' THEN ARRAY[CASE WHEN w.post_processing THEN 'post_processing' ELSE 'quality_check' END,cancellation]
            WHEN 'post_processing' THEN ARRAY['quality_check',cancellation]
            WHEN 'quality_check' THEN CASE WHEN partner_view THEN ARRAY[]::text[] ELSE
                ARRAY[CASE WHEN w.packaging THEN 'packaging' ELSE 'ready' END,'rework','printing',cancellation] END
            WHEN 'rework' THEN ARRAY['printing',cancellation]
            WHEN 'packaging' THEN ARRAY['ready',cancellation]
            WHEN 'ready' THEN CASE WHEN partner_view THEN ARRAY[]::text[] ELSE ARRAY['completed','cancelled'] END
            ELSE ARRAY[]::text[]
        END, NULL)
    END
    FROM manufacturing_workflow w CROSS JOIN LATERAL
        (SELECT CASE WHEN NOT partner_view THEN 'cancelled' END AS cancellation) c
$$;
