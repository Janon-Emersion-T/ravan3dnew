INSERT INTO permissions(name) VALUES ('manufacturing.pricing.manage');
INSERT INTO role_permissions SELECT r.id,p.id FROM roles r CROSS JOIN permissions p
WHERE r.name='Super Admin' AND p.name='manufacturing.pricing.manage';

CREATE TABLE manufacturing_retail_policy (
    singleton boolean PRIMARY KEY DEFAULT true CHECK (singleton),
    revision bigint NOT NULL DEFAULT 1,
    method text NOT NULL CHECK (method IN ('markup','margin')),
    rate_basis_points integer NOT NULL CHECK (rate_basis_points BETWEEN 0 AND 9000),
    payment_basis_points integer NOT NULL CHECK (payment_basis_points BETWEEN 0 AND 2000),
    payment_fixed_cents integer NOT NULL CHECK (payment_fixed_cents BETWEEN 0 AND 100000),
    packaging_cents integer NOT NULL CHECK (packaging_cents BETWEEN 0 AND 1000000),
    overhead_cents integer NOT NULL CHECK (overhead_cents BETWEEN 0 AND 1000000),
    minimum_cents integer NOT NULL CHECK (minimum_cents BETWEEN 0 AND 100000000),
    membership_discount boolean NOT NULL,
    CHECK (method='markup' OR rate_basis_points+payment_basis_points<=9500)
);
INSERT INTO manufacturing_retail_policy(method,rate_basis_points,payment_basis_points,payment_fixed_cents,
    packaging_cents,overhead_cents,minimum_cents,membership_discount) VALUES('markup',0,0,0,0,0,0,false);

CREATE TABLE studio_manufacturing_prices (
    quote_id uuid PRIMARY KEY REFERENCES studio_quotes(id),
    approval_id uuid NOT NULL REFERENCES manufacturing_approved_quotes(request_id),
    snapshot jsonb NOT NULL,
    created_at timestamptz NOT NULL DEFAULT now()
);
CREATE INDEX studio_manufacturing_prices_approval ON studio_manufacturing_prices(approval_id);
