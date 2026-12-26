INSERT INTO permissions(name) VALUES ('payments.configure'), ('payments.reconcile');
INSERT INTO role_permissions
SELECT r.id,p.id FROM roles r CROSS JOIN permissions p
WHERE r.name='Super Admin' AND p.name IN ('payments.configure','payments.reconcile');

CREATE TABLE payment_settings (
    singleton boolean PRIMARY KEY DEFAULT true CHECK (singleton),
    stripe_enabled boolean NOT NULL DEFAULT false
);
INSERT INTO payment_settings DEFAULT VALUES;

ALTER TABLE commerce_orders DROP CONSTRAINT commerce_orders_payment_method_check;
ALTER TABLE commerce_orders ADD CHECK (payment_method IN ('cash_on_collection','stripe'));
ALTER TABLE commerce_orders ADD UNIQUE (id,user_id);

CREATE TABLE commerce_payables (
    id uuid PRIMARY KEY,
    order_id uuid NOT NULL UNIQUE,
    user_id uuid NOT NULL,
    price_version uuid NOT NULL,
    currency text NOT NULL CHECK (currency='CAD'),
    subtotal_cents bigint NOT NULL CHECK (subtotal_cents >= 0),
    tax_cents bigint NOT NULL CHECK (tax_cents >= 0),
    discount_cents bigint NOT NULL DEFAULT 0 CHECK (discount_cents >= 0),
    total_cents bigint NOT NULL CHECK (total_cents = subtotal_cents + tax_cents - discount_cents AND total_cents >= 50),
    return_url text NOT NULL,
    expires_at timestamptz NOT NULL,
    stripe_session text UNIQUE,
    stripe_intent text UNIQUE,
    status text NOT NULL DEFAULT 'creating' CHECK (status IN ('creating','open','paid','expired')),
    created_at timestamptz NOT NULL DEFAULT now(),
    updated_at timestamptz NOT NULL DEFAULT now(),
    FOREIGN KEY (order_id,user_id) REFERENCES commerce_orders(id,user_id)
);
CREATE INDEX commerce_payables_pending ON commerce_payables (expires_at)
WHERE status='open';

CREATE TABLE payment_events (
    provider_event_id text PRIMARY KEY,
    event_type text NOT NULL,
    payable_id uuid REFERENCES commerce_payables(id),
    received_at timestamptz NOT NULL DEFAULT now()
);
