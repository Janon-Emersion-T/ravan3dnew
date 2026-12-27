ALTER TABLE manufacturing_assignments DROP CONSTRAINT manufacturing_assignments_state_check;
ALTER TABLE manufacturing_assignments ADD CHECK (state IN ('issued','accepted','preparation','printing',
    'post_processing','quality_check','rework','packaging','ready','dispatched','delivered','completed','rejected','cancelled'));

INSERT INTO permissions(name) VALUES ('manufacturing.shipments.manage');
INSERT INTO role_permissions SELECT r.id,p.id FROM roles r CROSS JOIN permissions p
WHERE r.name='Super Admin' AND p.name='manufacturing.shipments.manage';

CREATE TABLE manufacturing_shipments (
    id uuid PRIMARY KEY,
    assignment_id uuid NOT NULL REFERENCES manufacturing_assignments(id),
    quantity integer NOT NULL CHECK (quantity>0),
    carrier text NOT NULL,
    tracking_number text NOT NULL,
    tracking_url text,
    dispatched_by uuid NOT NULL REFERENCES users(id),
    dispatched_at timestamptz NOT NULL DEFAULT now(),
    delivered_by uuid REFERENCES users(id),
    delivered_at timestamptz,
    CHECK ((delivered_at IS NULL)=(delivered_by IS NULL)),
    UNIQUE (assignment_id,carrier,tracking_number)
);
CREATE INDEX manufacturing_shipments_assignment ON manufacturing_shipments(assignment_id,dispatched_at);

CREATE OR REPLACE FUNCTION manufacturing_available_stages(current_state text, partner_view boolean) RETURNS text[]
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
            WHEN 'delivered' THEN CASE WHEN partner_view THEN ARRAY[]::text[] ELSE ARRAY['completed'] END
            ELSE ARRAY[]::text[]
        END, NULL)
    END
    FROM manufacturing_workflow w CROSS JOIN LATERAL
        (SELECT CASE WHEN NOT partner_view THEN 'cancelled' END AS cancellation) c
$$;
