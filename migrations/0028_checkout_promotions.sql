INSERT INTO permissions(name) VALUES ('promotions.manage');
INSERT INTO role_permissions SELECT r.id,p.id FROM roles r CROSS JOIN permissions p
WHERE r.name='Super Admin' AND p.name='promotions.manage';

CREATE TABLE promotion_codes (
    id uuid PRIMARY KEY,
    code text NOT NULL UNIQUE CHECK (code ~ '^[A-Z0-9][A-Z0-9-]{2,31}$'),
    enabled boolean NOT NULL,
    kind text NOT NULL CHECK (kind IN ('percent','fixed','free_shipping','credits')),
    amount integer NOT NULL,
    customer_id uuid REFERENCES users(id),
    tier_id uuid REFERENCES membership_tiers(id),
    product_id uuid REFERENCES catalog_products(id),
    membership_stack boolean NOT NULL,
    starts_at timestamptz,
    ends_at timestamptz,
    max_uses integer CHECK (max_uses BETWEEN 1 AND 1000000),
    max_per_customer integer NOT NULL CHECK (max_per_customer BETWEEN 1 AND 1000000),
    actor uuid NOT NULL REFERENCES users(id),
    CHECK (ends_at IS NULL OR starts_at IS NULL OR ends_at>starts_at),
    CHECK ((kind='percent' AND amount BETWEEN 1 AND 10000)
        OR (kind='fixed' AND amount BETWEEN 1 AND 10000000)
        OR (kind='credits' AND amount BETWEEN 1 AND 1000)
        OR (kind='free_shipping' AND amount=0))
);

CREATE TABLE cart_promotion_codes (
    user_id uuid PRIMARY KEY REFERENCES users(id),
    promotion_id uuid NOT NULL REFERENCES promotion_codes(id)
);

CREATE TABLE commerce_promotion_redemptions (
    order_id uuid PRIMARY KEY REFERENCES commerce_orders(id),
    promotion_id uuid NOT NULL REFERENCES promotion_codes(id),
    user_id uuid NOT NULL REFERENCES users(id),
    snapshot jsonb NOT NULL,
    grant_id uuid UNIQUE REFERENCES studio_credit_grants(id),
    created_at timestamptz NOT NULL DEFAULT now()
);
CREATE INDEX promotion_redemptions_limits ON commerce_promotion_redemptions(promotion_id,user_id);
