ALTER TABLE commerce_refunds ADD COLUMN allocation jsonb,
    ADD COLUMN allocated_tax_cents bigint CHECK (allocated_tax_cents BETWEEN 0 AND amount_cents),
    ADD CHECK ((allocation IS NULL)=(allocated_tax_cents IS NULL));

CREATE OR REPLACE VIEW commerce_order_refund_tax AS
SELECT r.id AS refund_id,r.order_id,r.amount_cents,
       CASE WHEN o.tax_cents=0 THEN 0::bigint
            WHEN receipt.job_id IS NOT NULL THEN -receipt.tax_cents
            WHEN r.allocated_tax_cents IS NOT NULL THEN r.allocated_tax_cents
            WHEN r.amount_cents=o.total_cents AND NOT EXISTS (
                SELECT 1 FROM stripe_tax_jobs sale WHERE sale.order_id=o.id AND sale.refund_id IS NULL
            ) THEN o.tax_cents
       END AS tax_cents
FROM commerce_refunds r JOIN commerce_orders o ON o.id=r.order_id
LEFT JOIN stripe_tax_jobs j ON j.refund_id=r.id
LEFT JOIN stripe_tax_receipts receipt ON receipt.job_id=j.id
WHERE r.status='succeeded';
