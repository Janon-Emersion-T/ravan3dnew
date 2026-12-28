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
            WHEN c.kind='ai' THEN EXISTS (
               SELECT 1 FROM studio_usage u WHERE (u.status<>'released' OR u.provider_cost IS NOT NULL) AND u.project_id IN (
                   SELECT v.project_id FROM commerce_order_lines l JOIN studio_versions v ON v.id=l.studio_version_id WHERE l.order_id=$1
                   UNION SELECT r.project_id FROM commerce_orders o JOIN studio_quotes q ON q.id=o.studio_quote_id
                   JOIN studio_service_requests r ON r.id=q.request_id WHERE o.id=$1))
            ELSE false END AS unresolved_source,
       last.state AS review_state,last.observed_cents AS reviewed_cents,last.source_ids AS reviewed_ids
FROM categories c LEFT JOIN totals t ON t.kind=c.kind
LEFT JOIN LATERAL (SELECT state,observed_cents,source_ids FROM commerce_order_cost_reviews
                   WHERE order_id=$1 AND kind=c.kind ORDER BY sequence DESC LIMIT 1) last ON true
ORDER BY c.kind;
