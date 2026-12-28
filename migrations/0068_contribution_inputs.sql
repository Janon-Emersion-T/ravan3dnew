ALTER TABLE commerce_order_lines ADD UNIQUE (order_id,id);
ALTER TABLE commerce_order_expenses ADD COLUMN line_id uuid;
ALTER TABLE commerce_order_expenses ADD FOREIGN KEY (order_id,line_id) REFERENCES commerce_order_lines(order_id,id);

CREATE TABLE commerce_order_cost_reviews (
    id uuid PRIMARY KEY,
    sequence bigint GENERATED ALWAYS AS IDENTITY UNIQUE,
    order_id uuid NOT NULL REFERENCES commerce_orders(id),
    kind text NOT NULL CHECK (kind IN ('manufacturing','ai','packaging','shipping','processing','design','other')),
    state text NOT NULL CHECK (state IN ('unknown','confirmed_zero','not_applicable','complete')),
    observed_cents bigint,
    source_ids uuid[] NOT NULL,
    note text NOT NULL CHECK (length(note) BETWEEN 1 AND 1000),
    actor uuid NOT NULL REFERENCES users(id),
    recorded_at timestamptz NOT NULL DEFAULT now(),
    CHECK ((state='complete')=(observed_cents IS NOT NULL))
);
CREATE INDEX commerce_cost_review_latest ON commerce_order_cost_reviews(order_id,kind,sequence DESC);
CREATE TRIGGER commerce_cost_review_immutable BEFORE UPDATE OR DELETE ON commerce_order_cost_reviews
    FOR EACH ROW EXECUTE FUNCTION deny_commerce_expense_edit();

CREATE VIEW commerce_order_expense_allocations AS
WITH weights AS (
    SELECT e.id,e.order_id,e.kind,e.amount_cents,e.reverses,l.id AS line_id,
           CASE WHEN e.line_id IS NOT NULL THEN 1::numeric ELSE l.unit_cents::numeric*l.quantity END AS weight
    FROM commerce_order_expenses e JOIN commerce_order_lines l ON l.order_id=e.order_id
    WHERE e.reverses IS NULL AND (e.line_id IS NULL OR e.line_id=l.id)
), normalized AS (
    SELECT *,CASE WHEN sum(weight) OVER(PARTITION BY id)=0 THEN 1 ELSE weight END AS basis
    FROM weights
), shares AS (
    SELECT *,amount_cents*basis AS numerator,sum(basis) OVER(PARTITION BY id) AS denominator
    FROM normalized
), ranked AS (
    SELECT *,div(numerator,denominator) AS base,
           row_number() OVER(PARTITION BY id ORDER BY mod(numerator,denominator) DESC,line_id) AS priority
    FROM shares
), splits AS (
    SELECT id,order_id,kind,line_id,(base+CASE WHEN priority<=amount_cents-sum(base) OVER(PARTITION BY id) THEN 1 ELSE 0 END)::bigint AS cents
    FROM ranked
)
SELECT id AS expense_id,order_id,kind,line_id,cents FROM splits
UNION ALL
SELECT r.id,s.order_id,s.kind,s.line_id,-s.cents FROM splits s JOIN commerce_order_expenses r ON r.reverses=s.id;

CREATE VIEW commerce_order_refund_tax AS
SELECT r.id AS refund_id,r.order_id,r.amount_cents,
       CASE WHEN o.tax_cents=0 THEN 0::bigint
            WHEN receipt.job_id IS NOT NULL THEN -receipt.tax_cents
            WHEN r.amount_cents=o.total_cents AND NOT EXISTS (
                SELECT 1 FROM stripe_tax_jobs sale WHERE sale.order_id=o.id AND sale.refund_id IS NULL
            ) THEN o.tax_cents
       END AS tax_cents
FROM commerce_refunds r JOIN commerce_orders o ON o.id=r.order_id
LEFT JOIN stripe_tax_jobs j ON j.refund_id=r.id
LEFT JOIN stripe_tax_receipts receipt ON receipt.job_id=j.id
WHERE r.status='succeeded';

ALTER VIEW commerce_financial_activity RENAME TO commerce_financial_activity_before_refund_tax;
CREATE VIEW commerce_financial_activity AS
SELECT activity.kind,activity.stream,activity.reference,activity.occurred_at,activity.customer_id,
       activity.partner_id,activity.currency,activity.amount_micros,
       coalesce(activity.tax_micros,tax.tax_cents::numeric*10000) AS tax_micros,
       activity.shipping_micros,activity.date_basis
FROM commerce_financial_activity_before_refund_tax activity
LEFT JOIN commerce_order_refund_tax tax ON activity.kind='refund' AND activity.stream<>'membership' AND activity.reference=tax.refund_id::text;
