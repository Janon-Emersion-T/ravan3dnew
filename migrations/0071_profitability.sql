CREATE FUNCTION commerce_cost_evidence(uuid)
RETURNS TABLE(kind text, observed_cents bigint, source_ids uuid[], unresolved_source boolean,
              review_state text, reviewed_cents bigint, reviewed_ids uuid[])
LANGUAGE sql STABLE AS $$
WITH categories(kind) AS (VALUES ('manufacturing'),('ai'),('packaging'),('shipping'),('processing'),('design'),('other')),
manual AS (
    SELECT e.kind,e.id,e.amount_cents FROM commerce_order_expenses e
    WHERE e.order_id=$1 AND e.reverses IS NULL AND NOT EXISTS (SELECT 1 FROM commerce_order_expenses r WHERE r.reverses=e.id)
), work AS (
    SELECT a.id FROM manufacturing_assignments a JOIN manufacturing_requests r ON r.id=a.request_id
    WHERE r.order_id=$1 AND a.state NOT IN ('rejected','cancelled')
), supplier AS (
    SELECT i.id,i.state,i.total_cents FROM manufacturing_partner_invoices i
    JOIN manufacturing_assignments a ON a.id=i.assignment_id JOIN manufacturing_requests r ON r.id=a.request_id
    WHERE r.order_id=$1 AND i.state IN ('approved','submitted','disputed')
), known AS (
    SELECT kind,id,amount_cents FROM manual
    UNION ALL SELECT kind,expense_id,sum(cents)::bigint FROM commerce_shared_allocations WHERE order_id=$1 GROUP BY kind,expense_id
    UNION ALL SELECT 'manufacturing',id,total_cents FROM supplier WHERE state='approved'
    UNION ALL SELECT 'manufacturing',e.id,-e.amount_cents FROM manufacturing_invoice_settlements e
    JOIN supplier i ON i.id=e.invoice_id WHERE e.kind='credit' AND i.state='approved'
), totals AS (
    SELECT kind,array_agg(id ORDER BY id) AS source_ids,sum(amount_cents)::bigint AS observed_cents
    FROM known GROUP BY kind
)
SELECT c.kind,t.observed_cents,coalesce(t.source_ids,'{}') AS source_ids,
       CASE WHEN c.kind='manufacturing' THEN EXISTS (SELECT 1 FROM supplier WHERE state<>'approved')
           OR EXISTS (SELECT 1 FROM work WHERE NOT EXISTS (
               SELECT 1 FROM manufacturing_partner_invoices i WHERE i.assignment_id=work.id AND i.state='approved'))
            WHEN c.kind IN ('ai','design') THEN EXISTS (
               SELECT 1 FROM commerce_unresolved_project_costs u JOIN commerce_project_lines l ON l.project_id=u.project_id
               WHERE l.order_id=$1 AND u.kind=c.kind AND (c.kind='ai' OR l.origin='studio_design'))
            ELSE false END AS unresolved_source,
       last.state AS review_state,last.observed_cents AS reviewed_cents,last.source_ids AS reviewed_ids
FROM categories c LEFT JOIN totals t ON t.kind=c.kind
LEFT JOIN LATERAL (SELECT state,observed_cents,source_ids FROM commerce_order_cost_reviews
                   WHERE order_id=$1 AND kind=c.kind ORDER BY sequence DESC LIMIT 1) last ON true
ORDER BY c.kind;
$$;

CREATE VIEW commerce_reviewed_costs AS
SELECT o.id AS order_id,c.kind,c.observed_cents,
    CASE WHEN NOT c.unresolved_source AND c.source_ids=c.reviewed_ids THEN
        CASE WHEN c.review_state='complete' AND c.observed_cents=c.reviewed_cents THEN c.observed_cents
             WHEN c.review_state IN ('confirmed_zero','not_applicable') AND cardinality(c.source_ids)=0 THEN 0 END
    END AS confirmed_cents
FROM commerce_orders o CROSS JOIN LATERAL commerce_cost_evidence(o.id) c;

CREATE VIEW commerce_supplier_line_costs AS
SELECT r.order_id,r.order_line_id AS line_id,sum(i.total_cents-i.credits_cents) AS cents
FROM manufacturing_invoice_balances i JOIN manufacturing_assignments a ON a.id=i.assignment_id
JOIN manufacturing_requests r ON r.id=a.request_id
WHERE i.state='approved' GROUP BY r.order_id,r.order_line_id;

CREATE VIEW commerce_profit_sales AS
SELECT o.id AS order_id,o.user_id AS customer_id,f.occurred_at,o.subtotal_cents,o.shipping_cents,
    CASE WHEN refunds.total=o.total_cents THEN 0
         WHEN refunds.total<o.total_cents AND refunds.unknown=0 AND refunds.tax BETWEEN 0 AND least(o.tax_cents,refunds.total)
              AND o.total_cents-o.tax_cents-refunds.total+refunds.tax>=0
         THEN o.total_cents-o.tax_cents-refunds.total+refunds.tax END AS revenue,
    (p.snapshot->'amounts'->>'estimated_contribution_cents')::numeric AS estimate,
    (p.snapshot->'amounts'->>'amount_cents')::numeric AS quoted,
    (p.snapshot->'partner_quote'->>'total_cents')::numeric AS supplier_estimate
FROM commerce_financial_activity f JOIN commerce_orders o ON o.id=CASE WHEN f.kind='sale' AND f.stream<>'membership' THEN f.reference::uuid END
LEFT JOIN studio_manufacturing_prices p ON p.quote_id=o.studio_quote_id
CROSS JOIN LATERAL (
    SELECT coalesce(sum(amount_cents),0) AS total,coalesce(sum(tax_cents),0) AS tax,
           count(*) FILTER (WHERE tax_cents IS NULL) AS unknown
    FROM commerce_order_refund_tax WHERE order_id=o.id
) refunds
WHERE f.kind='sale' AND f.stream<>'membership';
