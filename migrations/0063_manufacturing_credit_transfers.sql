ALTER TABLE manufacturing_partner_invoices ADD UNIQUE (partner_id,id);

CREATE TABLE manufacturing_credit_transfers (
    id uuid PRIMARY KEY,
    partner_id uuid NOT NULL,
    source_invoice uuid NOT NULL,
    target_invoice uuid NOT NULL,
    amount_cents bigint NOT NULL CHECK (amount_cents BETWEEN 1 AND 100000000),
    note text NOT NULL,
    actor uuid NOT NULL REFERENCES users(id),
    created_at timestamptz NOT NULL DEFAULT now(),
    CHECK (source_invoice<>target_invoice),
    FOREIGN KEY (partner_id,source_invoice) REFERENCES manufacturing_partner_invoices(partner_id,id),
    FOREIGN KEY (partner_id,target_invoice) REFERENCES manufacturing_partner_invoices(partner_id,id)
);
CREATE INDEX manufacturing_credit_transfers_source ON manufacturing_credit_transfers(source_invoice);
CREATE INDEX manufacturing_credit_transfers_target ON manufacturing_credit_transfers(target_invoice);

CREATE VIEW manufacturing_invoice_balances AS
SELECT i.*,s.payments_cents,s.credits_cents,credits.applied_cents,debits.transferred_cents,
    i.total_cents-s.payments_cents-s.credits_cents-credits.applied_cents+debits.transferred_cents AS balance_cents
FROM manufacturing_partner_invoices i
CROSS JOIN LATERAL (
    SELECT coalesce(sum(amount_cents) FILTER(WHERE kind='payment'),0)::bigint AS payments_cents,
           coalesce(sum(amount_cents) FILTER(WHERE kind='credit'),0)::bigint AS credits_cents
    FROM manufacturing_invoice_settlements WHERE invoice_id=i.id
) s
CROSS JOIN LATERAL (SELECT coalesce(sum(amount_cents),0)::bigint AS applied_cents
    FROM manufacturing_credit_transfers WHERE target_invoice=i.id) credits
CROSS JOIN LATERAL (SELECT coalesce(sum(amount_cents),0)::bigint AS transferred_cents
    FROM manufacturing_credit_transfers WHERE source_invoice=i.id) debits;
