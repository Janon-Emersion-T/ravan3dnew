ALTER TABLE payment_settings ADD COLUMN evidence_photo_retention_days integer
    CHECK (evidence_photo_retention_days BETWEEN 1 AND 3650);
ALTER TABLE commerce_payment_evidence ADD COLUMN photograph_purged_at timestamptz,
    ADD CHECK (photograph_purged_at IS NULL OR photograph IS NULL);
CREATE INDEX commerce_payment_evidence_photo_age
    ON commerce_payment_evidence(submitted_at,id) WHERE photograph IS NOT NULL;

CREATE FUNCTION payment_evidence_photo_due(order_id uuid, submitted_at timestamptz)
RETURNS boolean LANGUAGE sql STABLE AS $$
    SELECT coalesce(
        o.status IN ('fulfilled','cancelled','expired')
        AND greatest($2,o.updated_at)+make_interval(days=>p.evidence_photo_retention_days)<=now()
        AND NOT EXISTS (SELECT 1 FROM commerce_refunds f WHERE f.order_id=o.id
            AND f.status IN ('initiating','pending','requires_action'))
        AND NOT EXISTS (SELECT 1 FROM commerce_refund_requests r
            LEFT JOIN commerce_refund_request_decisions d ON d.request_id=r.id
            LEFT JOIN commerce_refunds f ON f.request_id=r.id WHERE r.order_id=o.id
            AND (d.request_id IS NULL OR (d.approved_cents IS NOT NULL AND f.id IS NULL)))
        AND NOT EXISTS (SELECT 1 FROM stripe_order_disputes d WHERE d.order_id=o.id
            AND d.status NOT IN ('won','warning_closed','prevented')),
        false)
    FROM commerce_orders o CROSS JOIN payment_settings p WHERE o.id=$1
$$;
