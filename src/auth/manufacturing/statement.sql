WITH invoices AS (
    SELECT id,reference,total_cents FROM manufacturing_partner_invoices WHERE partner_id=$1
), movements AS (
    SELECT i.id AS invoice_id,(a.created_at AT TIME ZONE 'UTC')::date AS date,
           CASE WHEN a.details->>'state'='approved' THEN 'Approved invoice ' ELSE 'Approval withdrawn · ' END || i.reference AS description,
           CASE WHEN a.details->>'state'='approved' THEN i.total_cents ELSE -i.total_cents END AS amount
    FROM invoices i JOIN auth_audit_logs a ON a.details->>'invoice'=i.id::text
    WHERE a.event='manufacturing.invoice.decision'
      AND (a.details->>'state'='approved' OR a.details->>'from'='approved')
    UNION ALL
    SELECT i.id,s.effective_on,
           CASE WHEN s.kind='payment' THEN 'Settlement ' ELSE 'Credit note ' END || s.reference || ' · ' || i.reference,
           -s.amount_cents
    FROM invoices i JOIN manufacturing_invoice_settlements s ON s.invoice_id=i.id
    UNION ALL
    SELECT movement.invoice_id,(t.created_at AT TIME ZONE 'UTC')::date,movement.description,movement.amount
    FROM manufacturing_credit_transfers t JOIN invoices source ON source.id=t.source_invoice
    JOIN invoices target ON target.id=t.target_invoice
    CROSS JOIN LATERAL (VALUES
        (source.id,'Credit transferred from ' || source.reference || ' to ' || target.reference,t.amount_cents),
        (target.id,'Credit applied to ' || target.reference || ' from ' || source.reference,-t.amount_cents)
    ) movement(invoice_id,description,amount)
    WHERE t.partner_id=$1
), balances AS (
    SELECT invoice_id,coalesce(sum(amount) FILTER(WHERE date<$2),0) AS opening,sum(amount) AS closing
    FROM movements WHERE date<=$3 GROUP BY invoice_id
)
SELECT coalesce(sum(opening),0)::bigint AS opening,coalesce(sum(closing),0)::bigint AS closing,
       coalesce(sum(greatest(0,closing)),0)::bigint AS outstanding,
       coalesce(sum(greatest(0,-closing)),0)::bigint AS credits,
       (SELECT coalesce(jsonb_agg(to_jsonb(entry) ORDER BY date,description,amount),'[]') FROM (
           SELECT date,description,amount FROM movements WHERE date BETWEEN $2 AND $3
           ORDER BY date,description,amount,invoice_id LIMIT 1001
       ) entry) AS entries
FROM balances;
