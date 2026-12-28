INSERT INTO permissions(name) VALUES ('commerce.finance.report');
INSERT INTO role_permissions SELECT r.id,p.id FROM roles r CROSS JOIN permissions p
WHERE r.name='Super Admin' AND p.name='commerce.finance.report';

CREATE INDEX commerce_audit_paid_orders ON auth_audit_logs (created_at,(details->>'order'))
    WHERE event='commerce.order.status' AND details->>'status'='paid';

CREATE VIEW commerce_financial_activity AS
WITH paid_orders AS (
    SELECT details->>'order' AS order_id,min(created_at) AS paid_at
    FROM auth_audit_logs WHERE event='commerce.order.status' AND details->>'status'='paid'
    GROUP BY details->>'order'
), sale_stream AS (
    SELECT order_id,CASE WHEN count(DISTINCT stream)=1 THEN min(stream) ELSE 'mixed' END AS stream
    FROM (SELECT order_id,CASE origin
        WHEN 'catalog_product' THEN 'catalog' WHEN 'catalog_variant' THEN 'catalog'
        WHEN 'catalog_customized' THEN 'customized' WHEN 'studio_model' THEN 'studio_manufacturing'
        WHEN 'studio_design' THEN 'design' WHEN 'studio_digital' THEN 'digital' WHEN 'studio_credits' THEN 'credits'
        ELSE 'other' END AS stream FROM commerce_order_lines) lines GROUP BY order_id
)
SELECT 'sale'::text AS kind,coalesce(s.stream,'other') AS stream,o.id::text AS reference,p.paid_at AS occurred_at,
       o.user_id AS customer_id,NULL::uuid AS partner_id,'CAD'::text AS currency,
       o.total_cents::numeric * 10000 AS amount_micros,o.tax_cents::numeric * 10000 AS tax_micros,
       o.shipping_cents::numeric * 10000 AS shipping_micros,'payment confirmation'::text AS date_basis
FROM commerce_orders o JOIN paid_orders p ON p.order_id=o.id::text LEFT JOIN sale_stream s ON s.order_id=o.id
WHERE o.status IN ('paid','fulfilled')
UNION ALL
SELECT 'refund',coalesce(s.stream,'other'),r.id::text,r.updated_at,o.user_id,NULL,'CAD',r.amount_cents::numeric*10000,NULL,NULL,'refund confirmation'
FROM commerce_refunds r JOIN commerce_orders o ON o.id=r.order_id LEFT JOIN sale_stream s ON s.order_id=o.id WHERE r.status='succeeded'
UNION ALL
SELECT 'sale','membership',i.invoice_id,i.starts_at,s.user_id,NULL,'CAD',i.paid_cents::numeric*10000,NULL,NULL,'billing period start'
FROM membership_subscription_invoices i JOIN membership_subscriptions s ON s.id=i.subscription_id
UNION ALL
SELECT 'refund','membership',r.stripe_refund,r.created_at,s.user_id,NULL,'CAD',r.amount_cents::numeric*10000,NULL,NULL,'provider refund date'
FROM membership_subscription_refunds r JOIN membership_subscription_invoices i ON i.invoice_id=r.invoice_id
JOIN membership_subscriptions s ON s.id=i.subscription_id
UNION ALL
SELECT 'discount',coalesce(s.stream,'other'),o.id::text || '/' || d.promotion_id::text,p.paid_at,o.user_id,NULL,'CAD',
       (d.snapshot->>'discount_cents')::numeric*10000,NULL,NULL,'payment confirmation'
FROM commerce_promotion_redemptions d JOIN commerce_orders o ON o.id=d.order_id
JOIN paid_orders p ON p.order_id=o.id::text LEFT JOIN sale_stream s ON s.order_id=o.id
WHERE o.status IN ('paid','fulfilled') AND d.snapshot->>'discount_cents' ~ '^[1-9][0-9]{0,12}$'
UNION ALL
SELECT 'discount','membership',i.invoice_id,i.starts_at,s.user_id,NULL,'CAD',s.purchase_discount_cents::numeric*10000,
       NULL,NULL,'billing period start'
FROM membership_subscriptions s JOIN membership_subscription_invoices i ON i.invoice_id=s.purchase_promotion_invoice
WHERE s.purchase_discount_cents>0
UNION ALL
SELECT 'manufacturing_expense','manufacturing',a.id::text,a.created_at,o.user_id,i.partner_id,'CAD',
       i.total_cents::numeric*10000*CASE WHEN a.details->>'state'='approved' THEN 1 ELSE -1 END,NULL,NULL,'approval decision'
FROM manufacturing_partner_invoices i JOIN auth_audit_logs a ON a.details->>'invoice'=i.id::text
JOIN manufacturing_assignments m ON m.id=i.assignment_id JOIN manufacturing_requests r ON r.id=m.request_id
JOIN commerce_orders o ON o.id=r.order_id
WHERE a.event='manufacturing.invoice.decision' AND (a.details->>'state'='approved' OR a.details->>'from'='approved')
UNION ALL
SELECT 'manufacturing_expense','manufacturing',s.id::text,s.effective_on::timestamp AT TIME ZONE 'UTC',o.user_id,i.partner_id,'CAD',
       -s.amount_cents::numeric*10000,NULL,NULL,'credit note effective date'
FROM manufacturing_invoice_settlements s JOIN manufacturing_partner_invoices i ON i.id=s.invoice_id
JOIN manufacturing_assignments m ON m.id=i.assignment_id JOIN manufacturing_requests r ON r.id=m.request_id
JOIN commerce_orders o ON o.id=r.order_id WHERE s.kind='credit'
UNION ALL
SELECT 'provider_expense',u.provider,u.id::text,coalesce(u.settled_at,u.created_at),u.user_id,NULL,
       CASE WHEN upper(u.provider_currency) ~ '^[A-Z]{3}$' THEN upper(u.provider_currency) END,
       CASE WHEN u.provider_cost ~ '^[0-9]{1,12}(\.[0-9]{1,6})?$'
                  AND upper(u.provider_currency) ~ '^[A-Z]{3}$' THEN u.provider_cost::numeric*1000000 END,
       NULL,NULL,CASE WHEN u.settled_at IS NULL THEN 'request date' ELSE 'provider accounting date' END
FROM studio_usage u;
