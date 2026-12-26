INSERT INTO permissions(name) VALUES ('commerce.configure'), ('orders.manage'), ('payments.confirm');
INSERT INTO role_permissions
SELECT r.id, p.id FROM roles r CROSS JOIN permissions p
WHERE r.name = 'Super Admin' AND p.name IN ('commerce.configure', 'orders.manage', 'payments.confirm');

CREATE TABLE collection_policy (
    singleton boolean PRIMARY KEY DEFAULT true CHECK (singleton),
    enabled boolean NOT NULL DEFAULT false,
    revision bigint NOT NULL DEFAULT 1,
    location text NOT NULL DEFAULT '',
    instructions text NOT NULL DEFAULT '',
    tax_basis_points integer NOT NULL DEFAULT 0 CHECK (tax_basis_points BETWEEN 0 AND 3000),
    hold_hours integer NOT NULL DEFAULT 48 CHECK (hold_hours BETWEEN 1 AND 720)
);
INSERT INTO collection_policy DEFAULT VALUES;

CREATE TABLE commerce_orders (
    id uuid PRIMARY KEY,
    user_id uuid NOT NULL REFERENCES users(id),
    checkout_key uuid NOT NULL,
    status text NOT NULL DEFAULT 'awaiting_payment'
        CHECK (status IN ('awaiting_payment', 'paid', 'fulfilled', 'cancelled', 'expired')),
    payment_method text NOT NULL CHECK (payment_method = 'cash_on_collection'),
    delivery_method text NOT NULL CHECK (delivery_method = 'collection'),
    currency text NOT NULL CHECK (currency = 'CAD'),
    subtotal_cents bigint NOT NULL CHECK (subtotal_cents >= 0),
    tax_cents bigint NOT NULL CHECK (tax_cents >= 0),
    total_cents bigint NOT NULL CHECK (total_cents = subtotal_cents + tax_cents),
    policy_revision bigint NOT NULL,
    tax_basis_points integer NOT NULL,
    location text NOT NULL,
    instructions text NOT NULL,
    expires_at timestamptz NOT NULL,
    created_at timestamptz NOT NULL DEFAULT now(),
    updated_at timestamptz NOT NULL DEFAULT now(),
    UNIQUE (user_id, checkout_key)
);
CREATE INDEX commerce_orders_user_idx ON commerce_orders (user_id, created_at DESC);
CREATE INDEX commerce_orders_expiry_idx ON commerce_orders (expires_at)
    WHERE status = 'awaiting_payment';

CREATE TABLE commerce_order_lines (
    id uuid PRIMARY KEY,
    order_id uuid NOT NULL REFERENCES commerce_orders(id),
    product_id uuid NOT NULL REFERENCES catalog_products(id),
    variant_id uuid REFERENCES catalog_product_variants(id),
    origin text NOT NULL CHECK (origin IN ('catalog_product', 'catalog_variant')),
    quantity integer NOT NULL CHECK (quantity BETWEEN 1 AND 99),
    unit_cents bigint NOT NULL CHECK (unit_cents >= 0),
    stock_reserved boolean NOT NULL,
    specification jsonb NOT NULL
);
CREATE INDEX commerce_order_lines_order_idx ON commerce_order_lines (order_id);
