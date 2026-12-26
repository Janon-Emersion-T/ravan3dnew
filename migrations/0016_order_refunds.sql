INSERT INTO permissions(name) VALUES ('payments.refund');
INSERT INTO role_permissions
SELECT r.id,p.id FROM roles r CROSS JOIN permissions p
WHERE r.name='Super Admin' AND p.name='payments.refund';

CREATE TABLE commerce_refunds (
    id uuid PRIMARY KEY,
    order_id uuid NOT NULL REFERENCES commerce_orders(id),
    actor uuid NOT NULL REFERENCES users(id),
    amount_cents bigint NOT NULL CHECK (amount_cents > 0),
    reason text NOT NULL CHECK (length(btrim(reason)) BETWEEN 1 AND 500),
    method text NOT NULL CHECK (method IN ('cash_on_collection','stripe')),
    status text NOT NULL CHECK (status IN ('initiating','pending','requires_action','succeeded','failed','canceled')),
    stripe_refund text UNIQUE,
    created_at timestamptz NOT NULL DEFAULT now(),
    updated_at timestamptz NOT NULL DEFAULT now(),
    CHECK (method='stripe' OR (stripe_refund IS NULL AND status='succeeded'))
);
CREATE INDEX commerce_refunds_order ON commerce_refunds(order_id,created_at DESC);
ALTER TABLE payment_events ADD COLUMN refund_id uuid REFERENCES commerce_refunds(id);
