CREATE TABLE stripe_subscription_dispute_events (
    event_id text PRIMARY KEY,
    event_type text NOT NULL,
    payment_intent text NOT NULL,
    dispute_id text NOT NULL,
    provider_created_at timestamptz NOT NULL,
    status text NOT NULL,
    amount_cents bigint NOT NULL CHECK (amount_cents>0),
    reason text NOT NULL,
    evidence_due_at timestamptz,
    received_at timestamptz NOT NULL DEFAULT now()
);

CREATE INDEX stripe_subscription_disputes_intent
    ON stripe_subscription_dispute_events(payment_intent,dispute_id,provider_created_at DESC);

CREATE VIEW stripe_subscription_disputes AS
SELECT DISTINCT ON (p.stripe_payment_intent,d.dispute_id)
    p.invoice_id,d.payment_intent,d.dispute_id,d.status,d.amount_cents,d.reason,d.evidence_due_at,d.provider_created_at
FROM membership_subscription_payments p
JOIN stripe_subscription_dispute_events d ON d.payment_intent=p.stripe_payment_intent
WHERE d.amount_cents<=p.paid_cents
ORDER BY p.stripe_payment_intent,d.dispute_id,d.provider_created_at DESC,
         (d.status IN ('won','lost','warning_closed','prevented')) DESC,d.event_id DESC;

CREATE VIEW membership_dispute_adjusted_invoices AS
SELECT i.*,
    EXISTS (SELECT 1 FROM stripe_subscription_disputes d WHERE d.invoice_id=i.invoice_id
            AND d.status NOT IN ('won','warning_closed','prevented')) AS dispute_held,
    greatest(0,i.paid_cents-i.refunded_cents-coalesce((
        SELECT sum(least(disputes.amount,greatest(0,p.paid_cents-coalesce(refunds.amount,0))))
        FROM membership_subscription_payments p
        CROSS JOIN LATERAL (
            SELECT sum(d.amount_cents) AS amount FROM stripe_subscription_disputes d
            WHERE d.payment_intent=p.stripe_payment_intent AND d.status NOT IN ('won','warning_closed','prevented')
        ) disputes
        CROSS JOIN LATERAL (
            SELECT sum(r.amount_cents) AS amount FROM membership_subscription_refunds r
            WHERE r.stripe_payment_intent=p.stripe_payment_intent
        ) refunds
        WHERE p.invoice_id=i.invoice_id AND disputes.amount IS NOT NULL
    ),0)) AS qualifying_cents
FROM membership_subscription_invoices i;

CREATE FUNCTION membership_credit_dispute_held(grant_uuid uuid) RETURNS boolean
LANGUAGE sql STABLE AS $$
    SELECT EXISTS (
        SELECT 1 FROM membership_monthly_grants mg
        JOIN stripe_subscription_disputes d ON d.invoice_id=mg.stripe_invoice
        WHERE mg.grant_id=grant_uuid AND d.status NOT IN ('won','warning_closed','prevented')
    )
$$;

CREATE OR REPLACE FUNCTION effective_membership(account uuid)
RETURNS TABLE(id uuid, name text, discount_basis_points integer, monthly_credits integer, configured_by uuid, source text)
LANGUAGE sql STABLE AS $$
    SELECT t.id,t.name,t.discount_basis_points,t.monthly_credits,t.configured_by,'manual'::text
      FROM membership_assignments a JOIN membership_tiers t ON t.id=a.tier_id
      WHERE a.user_id=account AND t.enabled
    UNION ALL
    SELECT t.id,t.name,t.discount_basis_points,t.monthly_credits,t.configured_by,'subscription'::text
      FROM membership_subscriptions s JOIN membership_tiers t ON t.id=s.tier_id
      WHERE s.user_id=account AND s.ended_at IS NULL AND t.enabled
        AND NOT EXISTS (SELECT 1 FROM membership_assignments a WHERE a.user_id=account)
        AND EXISTS (SELECT 1 FROM membership_dispute_adjusted_invoices i WHERE i.subscription_id=s.id
                    AND i.starts_at<=now() AND i.ends_at>now() AND i.replaced_at IS NULL AND NOT i.dispute_held AND (i.paid_cents=0 OR i.refunded_cents<i.paid_cents))
    UNION ALL
    (
      SELECT t.id,t.name,t.discount_basis_points,t.monthly_credits,t.configured_by,'spending'::text
      FROM membership_tiers t
      WHERE t.enabled AND t.spend_floor_cents IS NOT NULL
        AND NOT EXISTS(SELECT 1 FROM membership_assignments a WHERE a.user_id=account)
        AND NOT EXISTS (SELECT 1 FROM membership_subscriptions s JOIN membership_tiers st ON st.id=s.tier_id
            JOIN membership_dispute_adjusted_invoices i ON i.subscription_id=s.id
            WHERE s.user_id=account AND s.ended_at IS NULL AND st.enabled AND i.starts_at<=now() AND i.ends_at>now() AND i.replaced_at IS NULL AND NOT i.dispute_held AND (i.paid_cents=0 OR i.refunded_cents<i.paid_cents))
        AND t.spend_floor_cents <= (
          SELECT coalesce(sum(o.total_cents - coalesce((SELECT sum(r.amount_cents) FROM commerce_refunds r
              WHERE r.order_id=o.id AND r.status='succeeded'),0)),0)
          FROM commerce_orders o WHERE o.user_id=account AND o.status IN ('paid','fulfilled') AND o.currency='CAD'
        ) + (
          SELECT coalesce(sum(i.qualifying_cents),0)
          FROM membership_dispute_adjusted_invoices i JOIN membership_subscriptions s ON s.id=i.subscription_id
          WHERE s.user_id=account
        )
      ORDER BY t.priority DESC,t.spend_floor_cents DESC,t.id LIMIT 1
    )
$$;
