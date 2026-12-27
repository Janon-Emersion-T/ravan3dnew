ALTER TABLE membership_subscription_invoices ADD COLUMN refunded_cents integer NOT NULL DEFAULT 0
    CHECK (refunded_cents BETWEEN 0 AND paid_cents);
ALTER TABLE membership_subscription_invoices ADD COLUMN stripe_payment_intent text UNIQUE;

CREATE TABLE membership_subscription_refunds (
    stripe_refund text PRIMARY KEY,
    invoice_id text NOT NULL REFERENCES membership_subscription_invoices(invoice_id),
    amount_cents integer NOT NULL CHECK (amount_cents>0),
    created_at timestamptz NOT NULL,
    recorded_at timestamptz NOT NULL DEFAULT now()
);
CREATE INDEX membership_refunds_by_invoice ON membership_subscription_refunds(invoice_id);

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
        AND EXISTS (SELECT 1 FROM membership_subscription_invoices i WHERE i.subscription_id=s.id
                    AND i.starts_at<=now() AND i.ends_at>now() AND i.replaced_at IS NULL AND (i.paid_cents=0 OR i.refunded_cents<i.paid_cents))
    UNION ALL
    (
      SELECT t.id,t.name,t.discount_basis_points,t.monthly_credits,t.configured_by,'spending'::text
      FROM membership_tiers t
      WHERE t.enabled AND t.spend_floor_cents IS NOT NULL
        AND NOT EXISTS(SELECT 1 FROM membership_assignments a WHERE a.user_id=account)
        AND NOT EXISTS (SELECT 1 FROM membership_subscriptions s JOIN membership_tiers st ON st.id=s.tier_id
            JOIN membership_subscription_invoices i ON i.subscription_id=s.id
            WHERE s.user_id=account AND s.ended_at IS NULL AND st.enabled AND i.starts_at<=now() AND i.ends_at>now() AND i.replaced_at IS NULL AND (i.paid_cents=0 OR i.refunded_cents<i.paid_cents))
        AND t.spend_floor_cents <= (
          SELECT coalesce(sum(o.total_cents - coalesce((SELECT sum(r.amount_cents) FROM commerce_refunds r
              WHERE r.order_id=o.id AND r.status='succeeded'),0)),0)
          FROM commerce_orders o WHERE o.user_id=account AND o.status IN ('paid','fulfilled') AND o.currency='CAD'
        ) + (
          SELECT coalesce(sum(i.paid_cents-i.refunded_cents),0)
          FROM membership_subscription_invoices i JOIN membership_subscriptions s ON s.id=i.subscription_id
          WHERE s.user_id=account
        )
      ORDER BY t.priority DESC,t.spend_floor_cents DESC,t.id LIMIT 1
    )
$$;
