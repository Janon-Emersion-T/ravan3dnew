INSERT INTO permissions(name) VALUES ('customization.review');
INSERT INTO role_permissions
SELECT r.id, p.id FROM roles r CROSS JOIN permissions p
WHERE r.name = 'Super Admin' AND p.name = 'customization.review';

CREATE TABLE catalog_customization_rules (
    product_id uuid PRIMARY KEY REFERENCES catalog_products(id),
    revision bigint NOT NULL DEFAULT 1,
    enabled boolean NOT NULL DEFAULT false,
    independent_scaling boolean NOT NULL DEFAULT false,
    min_scale_percent integer NOT NULL CHECK (min_scale_percent BETWEEN 10 AND 100),
    max_scale_percent integer NOT NULL CHECK (max_scale_percent BETWEEN 100 AND 300),
    base_print_minutes integer NOT NULL CHECK (base_print_minutes BETWEEN 1 AND 10080),
    surcharge_cents bigint NOT NULL CHECK (surcharge_cents BETWEEN 0 AND 10000000),
    max_quantity integer NOT NULL CHECK (max_quantity BETWEEN 1 AND 99)
);

CREATE TABLE catalog_customization_requests (
    id uuid NOT NULL,
    user_id uuid NOT NULL REFERENCES users(id),
    product_id uuid NOT NULL REFERENCES catalog_products(id),
    variant_id uuid REFERENCES catalog_product_variants(id),
    rules_revision bigint NOT NULL,
    snapshot jsonb NOT NULL,
    status text NOT NULL DEFAULT 'requested' CHECK (status IN ('requested', 'quoted', 'declined')),
    quoted_cents bigint CHECK (quoted_cents >= 0),
    review_note text,
    reviewed_by uuid REFERENCES users(id),
    reviewed_at timestamptz,
    created_at timestamptz NOT NULL DEFAULT now(),
    PRIMARY KEY (user_id, id),
    CHECK ((status = 'quoted') = (quoted_cents IS NOT NULL))
);
CREATE INDEX catalog_customization_requests_queue_idx
    ON catalog_customization_requests (status, created_at DESC, user_id, id);
