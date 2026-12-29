WITH current_day AS (SELECT (now() AT TIME ZONE 'UTC')::date AS today),
outstanding AS (
    SELECT 'customer'::text AS side,o.id::text AS reference,o.user_id AS customer_id,NULL::uuid AS partner_id,
           (o.expires_at AT TIME ZONE 'UTC')::date AS due_on,o.total_cents-coalesce(m.received_cents,0) AS amount_cents,
           CASE WHEN m.received_cents IS NULL THEN 'payment hold expiry' ELSE 'original payment due date' END AS due_basis,o.id AS record_id,o.id AS order_id,
           o.total_cents AS original_cents,coalesce(m.received_cents,0) AS payments_cents,0::bigint AS credits_cents,
           0::bigint AS applied_cents,false AS disputed,o.payment_method AS method,p.status AS payable_status
    FROM commerce_orders o LEFT JOIN commerce_payables p ON p.order_id=o.id
    LEFT JOIN commerce_manual_payment_totals m ON m.order_id=o.id
    WHERE $3::uuid IS NULL AND ($1::text IS NULL OR $1='customer')
      AND ($2::uuid IS NULL OR o.user_id=$2) AND o.status='awaiting_payment' AND o.total_cents>coalesce(m.received_cents,0)
      AND p.status IS DISTINCT FROM 'paid'
    UNION ALL
    SELECT 'partner',i.reference,o.user_id,i.partner_id,
           (i.created_at AT TIME ZONE 'UTC')::date+coalesce((a.cost_snapshot->>'payment_terms_days')::integer,p.payment_terms_days),
           i.balance_cents,CASE WHEN a.cost_snapshot ? 'payment_terms_days' THEN 'invoice date plus assignment terms'
               ELSE 'invoice date plus current partner terms' END,
           i.id,o.id,i.total_cents,i.payments_cents,i.credits_cents,i.applied_cents,i.state='disputed',NULL,NULL
    FROM manufacturing_invoice_balances i JOIN manufacturing_assignments a ON a.id=i.assignment_id
    JOIN manufacturing_requests r ON r.id=a.request_id JOIN commerce_orders o ON o.id=r.order_id
    JOIN manufacturing_partners p ON p.id=i.partner_id
    WHERE ($1::text IS NULL OR $1='partner') AND ($2::uuid IS NULL OR o.user_id=$2)
      AND ($3::uuid IS NULL OR i.partner_id=$3) AND i.state IN ('approved','disputed') AND i.balance_cents>0
), aged AS (
    SELECT outstanding.*,greatest(0,today-due_on) AS days_overdue,
           CASE WHEN today>due_on THEN amount_cents ELSE 0 END AS overdue_cents,
           CASE WHEN today<=due_on THEN 'current' WHEN today-due_on<=$6 THEN '1-'||$6::text
                WHEN today-due_on<=$7 THEN ($6+1)::text||'-'||$7::text
                WHEN today-due_on<=$8 THEN ($7+1)::text||'-'||$8::text ELSE ($8+1)::text||'+' END AS bucket
    FROM outstanding CROSS JOIN current_day
    WHERE ($9::boolean IS NULL OR disputed=$9)
), page AS (
    SELECT * FROM aged ORDER BY due_on,side,reference,record_id LIMIT $4 OFFSET $5
), entries AS (
    SELECT page.*,coalesce((SELECT jsonb_agg(to_jsonb(t) ORDER BY t.occurred_at,t.id) FROM (
        SELECT s.id,s.kind,s.reference,s.amount_cents,s.effective_on::timestamp AT TIME ZONE 'UTC' AS occurred_at
        FROM manufacturing_invoice_settlements s WHERE page.side='partner' AND s.invoice_id=page.record_id
        UNION ALL
        SELECT c.id,'applied_credit',i.reference,c.amount_cents,c.created_at
        FROM manufacturing_credit_transfers c JOIN manufacturing_partner_invoices i ON i.id=c.source_invoice
        WHERE page.side='partner' AND c.target_invoice=page.record_id
        UNION ALL
        SELECT p.id,e.event_type,e.provider_event_id,NULL,e.received_at
        FROM commerce_payables p JOIN payment_events e ON e.payable_id=p.id
        WHERE page.side='customer' AND p.order_id=page.record_id
        UNION ALL
        SELECT r.id,'manual_receipt',r.reference,r.amount_cents,r.recorded_at
        FROM commerce_manual_receipts r WHERE page.side='customer' AND r.order_id=page.record_id
        UNION ALL
        SELECT r.id,'manual_reversal',x.reason,-r.amount_cents,x.recorded_at
        FROM commerce_manual_receipt_reversals x JOIN commerce_manual_receipts r ON r.id=x.receipt_id
        WHERE page.side='customer' AND r.order_id=page.record_id
    ) t),'[]') AS transactions FROM page
)
SELECT jsonb_build_object('summary',(SELECT coalesce(jsonb_agg(to_jsonb(s) ORDER BY side,bucket),'[]') FROM (
    SELECT side,bucket,count(*) AS count,sum(amount_cents)::text AS amount_cents FROM aged GROUP BY side,bucket
) s),'accounts',(SELECT coalesce(jsonb_agg(to_jsonb(a) ORDER BY side,account_id),'[]') FROM (
    SELECT side,coalesce(partner_id,customer_id) AS account_id,count(*) AS count,sum(amount_cents)::text AS amount_cents,
        sum(overdue_cents)::text AS overdue_cents,sum(CASE WHEN disputed THEN amount_cents ELSE 0 END)::text AS disputed_cents
    FROM aged GROUP BY side,coalesce(partner_id,customer_id)
) a),'entries',(SELECT coalesce(jsonb_agg(to_jsonb(e) ORDER BY due_on,side,reference,record_id),'[]') FROM entries e));
