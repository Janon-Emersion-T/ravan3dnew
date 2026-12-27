ALTER TABLE manufacturing_assignments ADD COLUMN quantity integer;
ALTER TABLE manufacturing_assignments ADD COLUMN production_started boolean NOT NULL DEFAULT false;
ALTER TABLE manufacturing_assignments ADD COLUMN allocation_released boolean NOT NULL DEFAULT false
    CHECK (NOT allocation_released OR (state='cancelled' AND production_started));
ALTER TABLE manufacturing_assignments ADD COLUMN cost_approval_id uuid REFERENCES manufacturing_approved_quotes(request_id);

UPDATE manufacturing_assignments a SET quantity=r.quantity,
    production_started=a.state IN ('printing','post_processing','quality_check','rework','packaging','ready','dispatched','delivered','completed')
        OR EXISTS (SELECT 1 FROM manufacturing_assignment_events e WHERE e.assignment_id=a.id
            AND e.state IN ('printing','post_processing','quality_check','rework','packaging','ready','dispatched','delivered','completed')),
    cost_approval_id=CASE WHEN a.cost_snapshot ? 'quote_revision' THEN p.approval_id END
FROM manufacturing_requests r
JOIN commerce_orders o ON o.id=r.order_id
LEFT JOIN studio_manufacturing_prices p ON p.quote_id=o.studio_quote_id
WHERE r.id=a.request_id;

ALTER TABLE manufacturing_assignments ALTER COLUMN quantity SET NOT NULL;
ALTER TABLE manufacturing_assignments ADD CHECK (quantity>0);

DROP INDEX manufacturing_assignment_active;
CREATE INDEX manufacturing_assignments_by_request ON manufacturing_assignments(request_id);
CREATE UNIQUE INDEX manufacturing_active_cost_approval ON manufacturing_assignments(cost_approval_id)
    WHERE cost_approval_id IS NOT NULL AND state NOT IN ('rejected','cancelled');

CREATE VIEW manufacturing_line_progress AS
SELECT r.order_line_id, r.quantity AS ordered_quantity,
    coalesce(sum(a.quantity) FILTER (WHERE a.state NOT IN ('rejected','cancelled')),0) AS allocated_quantity,
    coalesce(sum(a.quantity) FILTER (
        WHERE a.state NOT IN ('rejected','cancelled') OR (a.production_started AND NOT a.allocation_released)),0) AS committed_quantity,
    coalesce(sum(a.quantity) FILTER (WHERE a.state IN ('ready','dispatched','delivered','completed')
        OR (a.state='cancelled' AND EXISTS (SELECT 1 FROM manufacturing_assignment_events e
            WHERE e.assignment_id=a.id AND e.state='ready'))),0) AS manufactured_quantity,
    coalesce(sum(a.quantity) FILTER (WHERE a.state IN ('delivered','completed')),0) AS completed_quantity,
    coalesce(sum(s.shipped),0)::bigint AS shipped_quantity,
    coalesce(sum(s.delivered),0)::bigint AS delivered_quantity,
    coalesce(sum(a.quantity) FILTER (WHERE a.destination='direct' AND a.state NOT IN ('cancelled','rejected')),0)
        AS direct_allocated_quantity,
    coalesce(sum(s.delivered) FILTER (WHERE a.destination='direct'),0)::bigint AS directly_delivered_quantity
FROM manufacturing_requests r
LEFT JOIN manufacturing_assignments a ON a.request_id=r.id
LEFT JOIN LATERAL (
    SELECT sum(quantity) AS shipped, sum(quantity) FILTER (WHERE delivered_at IS NOT NULL) AS delivered
    FROM manufacturing_shipments WHERE assignment_id=a.id
) s ON true
GROUP BY r.order_line_id,r.quantity;
