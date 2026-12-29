CREATE TABLE commerce_manual_receipts (
    id uuid PRIMARY KEY,
    order_id uuid NOT NULL REFERENCES commerce_orders(id),
    actor uuid NOT NULL REFERENCES users(id),
    method text NOT NULL CHECK (method IN ('cash_on_collection','bank_transfer')),
    amount_cents bigint NOT NULL CHECK (amount_cents > 0),
    reference text NOT NULL CHECK (length(reference) BETWEEN 1 AND 120),
    recorded_at timestamptz NOT NULL DEFAULT now()
);
CREATE UNIQUE INDEX commerce_manual_receipt_reference
    ON commerce_manual_receipts(method,lower(reference));
CREATE INDEX commerce_manual_receipt_order ON commerce_manual_receipts(order_id);

CREATE TABLE commerce_manual_receipt_reversals (
    receipt_id uuid PRIMARY KEY REFERENCES commerce_manual_receipts(id),
    actor uuid NOT NULL REFERENCES users(id),
    reason text NOT NULL CHECK (length(reason) BETWEEN 1 AND 500),
    recorded_at timestamptz NOT NULL DEFAULT now()
);

CREATE FUNCTION deny_manual_payment_history_edit() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    RAISE EXCEPTION 'Verified manual payment history is append-only';
END
$$;
CREATE TRIGGER commerce_manual_receipt_immutable
    BEFORE UPDATE OR DELETE ON commerce_manual_receipts
    FOR EACH ROW EXECUTE FUNCTION deny_manual_payment_history_edit();
CREATE TRIGGER commerce_manual_reversal_immutable
    BEFORE UPDATE OR DELETE ON commerce_manual_receipt_reversals
    FOR EACH ROW EXECUTE FUNCTION deny_manual_payment_history_edit();

CREATE VIEW commerce_manual_payment_totals AS
    SELECT r.order_id,sum(r.amount_cents)::bigint AS received_cents
    FROM commerce_manual_receipts r
    WHERE NOT EXISTS (SELECT 1 FROM commerce_manual_receipt_reversals x WHERE x.receipt_id=r.id)
    GROUP BY r.order_id;
