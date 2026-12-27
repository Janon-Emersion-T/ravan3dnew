CREATE TABLE stripe_tax_jobs (
    id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    order_id uuid NOT NULL REFERENCES commerce_orders(id),
    refund_id uuid UNIQUE REFERENCES commerce_refunds(id),
    calculation_id text NOT NULL,
    reference text NOT NULL UNIQUE,
    gross_cents bigint NOT NULL CHECK (gross_cents >= 0),
    original_gross_cents bigint NOT NULL CHECK (original_gross_cents >= gross_cents),
    original_tax_cents bigint NOT NULL CHECK (original_tax_cents BETWEEN 0 AND original_gross_cents),
    state text NOT NULL DEFAULT 'pending' CHECK (state IN ('pending','retry','posted','review')),
    attempts integer NOT NULL DEFAULT 0 CHECK (attempts >= 0),
    first_attempt_at timestamptz,
    next_attempt_at timestamptz NOT NULL DEFAULT now()
);
CREATE UNIQUE INDEX stripe_tax_one_sale ON stripe_tax_jobs(order_id) WHERE refund_id IS NULL;
CREATE INDEX stripe_tax_job_order ON stripe_tax_jobs(order_id,id);
CREATE INDEX stripe_tax_due ON stripe_tax_jobs(next_attempt_at,id) WHERE state IN ('pending','retry');

CREATE TABLE stripe_tax_receipts (
    job_id bigint PRIMARY KEY REFERENCES stripe_tax_jobs(id),
    provider_id text NOT NULL UNIQUE,
    posted_at timestamptz NOT NULL,
    net_cents bigint NOT NULL,
    tax_cents bigint NOT NULL,
    line_snapshot jsonb NOT NULL
);
CREATE FUNCTION deny_stripe_tax_receipt_edit() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    RAISE EXCEPTION 'Stripe Tax receipts are immutable';
END
$$;
CREATE TRIGGER stripe_tax_receipts_immutable
    BEFORE UPDATE OR DELETE ON stripe_tax_receipts
    FOR EACH ROW EXECUTE FUNCTION deny_stripe_tax_receipt_edit();

INSERT INTO stripe_tax_jobs(order_id,calculation_id,reference,gross_cents,original_gross_cents,original_tax_cents)
SELECT o.id,o.delivery_snapshot->>'stripe_tax_calculation','ravan-sale-'||o.id,o.total_cents,o.total_cents,o.tax_cents
FROM commerce_orders o
WHERE o.status IN ('paid','fulfilled') AND o.delivery_snapshot->>'stripe_tax_calculation' IS NOT NULL
ORDER BY o.created_at,o.id;

INSERT INTO stripe_tax_jobs(order_id,refund_id,calculation_id,reference,gross_cents,original_gross_cents,original_tax_cents)
SELECT j.order_id,r.id,j.calculation_id,'ravan-refund-'||r.id,r.amount_cents,j.original_gross_cents,j.original_tax_cents
FROM stripe_tax_jobs j JOIN commerce_refunds r ON r.order_id=j.order_id
WHERE j.refund_id IS NULL AND r.status='succeeded'
ORDER BY r.updated_at,r.id;
