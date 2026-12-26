INSERT INTO permissions(name) VALUES ('studio.sell_credits');
INSERT INTO role_permissions SELECT r.id,p.id FROM roles r CROSS JOIN permissions p
WHERE r.name='Super Admin' AND p.name='studio.sell_credits';

ALTER TABLE studio_credit_grants ADD COLUMN revoked_at timestamptz;

CREATE TABLE studio_credit_packages (
    id uuid PRIMARY KEY,
    name text NOT NULL CHECK (length(btrim(name)) BETWEEN 1 AND 80),
    credits integer NOT NULL CHECK (credits BETWEEN 1 AND 1000),
    price_cents bigint NOT NULL CHECK (price_cents BETWEEN 50 AND 10000000),
    expires_days integer CHECK (expires_days BETWEEN 1 AND 3650),
    enabled boolean NOT NULL DEFAULT false,
    configured_by uuid NOT NULL REFERENCES users(id),
    customer_id uuid REFERENCES users(id),
    updated_at timestamptz NOT NULL DEFAULT now()
);

CREATE TABLE studio_credit_tax_rules (
    province ca_province PRIMARY KEY,
    basis_points integer NOT NULL CHECK (basis_points BETWEEN 0 AND 3000)
);

ALTER TABLE commerce_orders DROP CONSTRAINT commerce_orders_check1;
ALTER TABLE commerce_orders ADD CONSTRAINT commerce_orders_channel_check CHECK (
    (delivery_method='collection' AND delivery_snapshot IS NULL AND shipping_cents=0 AND payment_method IN ('cash_on_collection','stripe'))
    OR (delivery_method='shipping' AND delivery_snapshot IS NOT NULL AND jsonb_typeof(delivery_snapshot)='object' AND payment_method IN ('bank_transfer','stripe'))
    OR (delivery_method='studio_credits' AND delivery_snapshot IS NULL AND shipping_cents=0 AND payment_method IN ('bank_transfer','stripe')
        AND catalog_request_id IS NULL AND studio_quote_id IS NULL)
);

ALTER TABLE commerce_order_lines DROP CONSTRAINT commerce_order_lines_check;
ALTER TABLE commerce_order_lines ADD CONSTRAINT commerce_order_lines_origin_check CHECK (
    (origin IN ('catalog_product','catalog_variant') AND product_id IS NOT NULL AND studio_version_id IS NULL)
    OR (origin='catalog_customized' AND product_id IS NOT NULL AND studio_version_id IS NULL AND NOT stock_reserved)
    OR (origin='studio_model' AND product_id IS NULL AND variant_id IS NULL AND studio_version_id IS NOT NULL AND NOT stock_reserved)
    OR (origin='studio_credits' AND product_id IS NULL AND variant_id IS NULL AND studio_version_id IS NULL AND NOT stock_reserved)
);

CREATE TABLE studio_credit_purchases (
    order_id uuid PRIMARY KEY REFERENCES commerce_orders(id),
    package_id uuid NOT NULL REFERENCES studio_credit_packages(id),
    configured_by uuid NOT NULL REFERENCES users(id),
    credits integer NOT NULL CHECK (credits BETWEEN 1 AND 1000),
    expires_days integer CHECK (expires_days BETWEEN 1 AND 3650),
    billing_snapshot jsonb NOT NULL CHECK (jsonb_typeof(billing_snapshot)='object'),
    grant_id uuid UNIQUE REFERENCES studio_credit_grants(id)
);
