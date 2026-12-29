CREATE TABLE stripe_order_dispute_events (
    event_id text PRIMARY KEY,
    event_type text NOT NULL,
    order_id uuid NOT NULL REFERENCES commerce_orders(id),
    dispute_id text NOT NULL,
    provider_created_at timestamptz NOT NULL,
    status text NOT NULL,
    amount_cents bigint NOT NULL CHECK (amount_cents>0),
    reason text NOT NULL,
    evidence_due_at timestamptz,
    received_at timestamptz NOT NULL DEFAULT now()
);
CREATE INDEX stripe_order_dispute_events_order ON stripe_order_dispute_events(order_id,dispute_id,provider_created_at DESC);
CREATE VIEW stripe_order_disputes AS
    SELECT DISTINCT ON (order_id,dispute_id) order_id,dispute_id,status,amount_cents,reason,evidence_due_at,provider_created_at
    FROM stripe_order_dispute_events
    ORDER BY order_id,dispute_id,provider_created_at DESC,
      (status IN ('won','lost','warning_closed','prevented')) DESC,event_id DESC;

CREATE OR REPLACE VIEW commerce_fulfillment_holds AS
SELECT r.order_id
FROM commerce_refunds r JOIN commerce_orders o ON o.id=r.order_id
WHERE r.status IN ('initiating','pending','requires_action','succeeded')
GROUP BY r.order_id,o.total_cents
HAVING bool_or(r.status IN ('initiating','pending','requires_action'))
    OR (count(*) FILTER (WHERE r.status='succeeded')>0
        AND sum(r.amount_cents) FILTER (WHERE r.status='succeeded')>=o.total_cents)
UNION
SELECT order_id FROM stripe_order_disputes WHERE status NOT IN ('won','warning_closed','prevented');
