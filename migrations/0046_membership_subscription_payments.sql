CREATE TABLE membership_subscription_payments (
    stripe_payment_intent text PRIMARY KEY,
    invoice_id text NOT NULL REFERENCES membership_subscription_invoices(invoice_id),
    paid_cents integer NOT NULL CHECK (paid_cents > 0),
    UNIQUE (invoice_id, stripe_payment_intent)
);

INSERT INTO membership_subscription_payments(stripe_payment_intent, invoice_id, paid_cents)
SELECT stripe_payment_intent, invoice_id, paid_cents
FROM membership_subscription_invoices
WHERE stripe_payment_intent IS NOT NULL;

ALTER TABLE membership_subscription_refunds ADD COLUMN stripe_payment_intent text;
UPDATE membership_subscription_refunds r SET stripe_payment_intent = i.stripe_payment_intent
FROM membership_subscription_invoices i WHERE i.invoice_id = r.invoice_id;
ALTER TABLE membership_subscription_refunds ALTER COLUMN stripe_payment_intent SET NOT NULL;
ALTER TABLE membership_subscription_refunds ADD FOREIGN KEY (invoice_id, stripe_payment_intent)
    REFERENCES membership_subscription_payments(invoice_id, stripe_payment_intent);
ALTER TABLE membership_subscription_invoices DROP COLUMN stripe_payment_intent;

CREATE TABLE membership_subscription_refund_requests (
    id uuid PRIMARY KEY,
    invoice_id text NOT NULL,
    stripe_payment_intent text NOT NULL,
    amount_cents integer NOT NULL CHECK (amount_cents > 0),
    actor uuid NOT NULL REFERENCES users(id),
    reason text NOT NULL CHECK (length(reason) BETWEEN 1 AND 300),
    status text NOT NULL DEFAULT 'requested'
        CHECK (status IN ('requested','pending','requires_action','succeeded','failed','canceled')),
    stripe_refund text UNIQUE,
    requested_at timestamptz NOT NULL DEFAULT now(),
    FOREIGN KEY (invoice_id, stripe_payment_intent)
        REFERENCES membership_subscription_payments(invoice_id, stripe_payment_intent)
);
CREATE INDEX membership_subscription_requests_by_payment
    ON membership_subscription_refund_requests(invoice_id, stripe_payment_intent);
