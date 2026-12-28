CREATE VIEW commerce_fulfillment_holds AS
SELECT r.order_id
FROM commerce_refunds r JOIN commerce_orders o ON o.id=r.order_id
WHERE r.status IN ('initiating','pending','requires_action','succeeded')
GROUP BY r.order_id,o.total_cents
HAVING bool_or(r.status IN ('initiating','pending','requires_action'))
    OR (count(*) FILTER (WHERE r.status='succeeded')>0
        AND sum(r.amount_cents) FILTER (WHERE r.status='succeeded')>=o.total_cents);

CREATE VIEW manufacturing_staff_queue AS
SELECT line.order_id,line.id AS line_id,line.origin,
    coalesce(line.specification->>'name',line.origin) AS name,
    orders.created_at AS order_created, quantity.required AS quantity,
    coalesce(p.allocated_quantity,0) AS allocated,
    coalesce(p.manufactured_quantity,0) AS manufactured,
    coalesce(p.shipped_quantity,0) AS shipped,
    coalesce(p.delivered_quantity,0) AS delivered,
    estimate.next_at AS estimated_completion,
    CASE
        WHEN held.order_id IS NOT NULL THEN 'held'
        WHEN orders.status='fulfilled' OR coalesce(p.directly_delivered_quantity,0)>=quantity.required THEN 'complete'
        WHEN coalesce(p.committed_quantity,0)<quantity.required THEN 'allocation'
        WHEN coalesce(p.allocated_quantity,0)<quantity.required THEN 'reconciliation'
        WHEN coalesce(p.manufactured_quantity,0)<quantity.required THEN 'production'
        WHEN coalesce(p.shipped_quantity,0)>coalesce(p.delivered_quantity,0) THEN 'transit'
        ELSE 'ready'
    END AS stage
FROM commerce_order_lines line
JOIN commerce_orders orders ON orders.id=line.order_id
LEFT JOIN commerce_fulfillment_holds held ON held.order_id=orders.id
LEFT JOIN manufacturing_line_progress p ON p.order_line_id=line.id
CROSS JOIN LATERAL (SELECT coalesce((line.specification->>'manufacturing_quantity')::integer,line.quantity) AS required) quantity
LEFT JOIN LATERAL (
    SELECT min(a.estimated_completion) AS next_at
    FROM manufacturing_requests r JOIN manufacturing_assignments a ON a.request_id=r.id
    WHERE r.order_line_id=line.id
      AND a.state IN ('issued','accepted','preparation','printing','post_processing','quality_check','rework','packaging')
) estimate ON true
WHERE orders.status IN ('paid','fulfilled')
  AND (line.origin IN ('catalog_customized','studio_model')
       OR (line.origin IN ('catalog_product','catalog_variant') AND line.specification->>'made_to_order'='true'));
