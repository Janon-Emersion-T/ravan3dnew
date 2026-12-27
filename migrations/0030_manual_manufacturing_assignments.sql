INSERT INTO permissions(name) VALUES ('manufacturing.assign');
INSERT INTO role_permissions SELECT r.id,p.id FROM roles r CROSS JOIN permissions p
WHERE r.name='Super Admin' AND p.name='manufacturing.assign';

CREATE TABLE manufacturing_requests (
    id uuid PRIMARY KEY,
    order_line_id uuid NOT NULL UNIQUE REFERENCES commerce_order_lines(id),
    order_id uuid NOT NULL REFERENCES commerce_orders(id),
    quantity integer NOT NULL CHECK (quantity>0),
    specification jsonb NOT NULL,
    created_by uuid NOT NULL REFERENCES users(id),
    created_at timestamptz NOT NULL DEFAULT now()
);
CREATE INDEX manufacturing_requests_by_order ON manufacturing_requests(order_id);

CREATE TABLE manufacturing_assignments (
    id uuid PRIMARY KEY,
    request_id uuid NOT NULL REFERENCES manufacturing_requests(id),
    offer_id uuid NOT NULL REFERENCES manufacturing_partner_offers(id),
    channel text NOT NULL CHECK (channel IN ('manual')),
    destination text NOT NULL CHECK (destination IN ('ravan','direct','collection')),
    state text NOT NULL CHECK (state IN ('issued','accepted','printing','quality_check','ready','completed','rejected','cancelled')),
    cost_snapshot jsonb NOT NULL,
    instruction text NOT NULL,
    issued_at timestamptz NOT NULL DEFAULT now(),
    updated_at timestamptz NOT NULL DEFAULT now(),
    issued_by uuid NOT NULL REFERENCES users(id)
);
CREATE UNIQUE INDEX manufacturing_assignment_active ON manufacturing_assignments(request_id)
WHERE state NOT IN ('rejected','cancelled');

CREATE TABLE manufacturing_assignment_events (
    id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    assignment_id uuid NOT NULL REFERENCES manufacturing_assignments(id),
    state text NOT NULL,
    note text NOT NULL,
    actor uuid NOT NULL REFERENCES users(id),
    recorded_at timestamptz NOT NULL DEFAULT now()
);
CREATE INDEX manufacturing_assignment_timeline ON manufacturing_assignment_events(assignment_id,id);
