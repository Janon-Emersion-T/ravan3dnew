ALTER TABLE membership_tiers ADD COLUMN billing_interval text NOT NULL DEFAULT 'month'
    CHECK (billing_interval IN ('month','year'));
ALTER TABLE membership_subscriptions ADD COLUMN billing_interval text NOT NULL DEFAULT 'month'
    CHECK (billing_interval IN ('month','year'));
ALTER TABLE membership_subscriptions ADD COLUMN failed_invoice text;
ALTER TABLE membership_subscription_invoices ADD COLUMN billing_interval text NOT NULL DEFAULT 'month'
    CHECK (billing_interval IN ('month','year'));
ALTER TABLE membership_subscription_invoices ADD COLUMN replaced_at timestamptz;
ALTER TABLE membership_subscription_invoices DROP CONSTRAINT membership_subscription_invoices_paid_cents_check;
ALTER TABLE membership_subscription_invoices ADD CHECK (paid_cents >= 0);
ALTER TABLE membership_monthly_grants DROP CONSTRAINT membership_monthly_grants_stripe_invoice_key;
CREATE INDEX membership_grants_by_invoice ON membership_monthly_grants(stripe_invoice) WHERE stripe_invoice IS NOT NULL;

CREATE TABLE membership_plan_changes (
    id uuid PRIMARY KEY,
    subscription_id uuid NOT NULL REFERENCES membership_subscriptions(id),
    from_price text NOT NULL,
    to_tier uuid NOT NULL REFERENCES membership_tiers(id),
    to_price text NOT NULL,
    to_cents integer NOT NULL CHECK (to_cents >= 50),
    to_interval text NOT NULL CHECK (to_interval IN ('month','year')),
    item_id text NOT NULL,
    base_invoice text NOT NULL,
    starts_at timestamptz NOT NULL,
    preview_total integer NOT NULL,
    preview_due integer NOT NULL CHECK (preview_due >= 0),
    status text NOT NULL DEFAULT 'previewed'
        CHECK (status IN ('previewed','submitting','pending','payment_failed','applied','voided')),
    invoice_id text UNIQUE,
    CHECK (from_price <> to_price)
);
CREATE UNIQUE INDEX membership_plan_change_inflight ON membership_plan_changes(subscription_id)
    WHERE status IN ('submitting','pending','payment_failed');
CREATE INDEX membership_plan_change_expiry ON membership_plan_changes(starts_at)
    WHERE status='previewed';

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
                    AND i.starts_at<=now() AND i.ends_at>now() AND i.replaced_at IS NULL)
    UNION ALL
    (
      SELECT t.id,t.name,t.discount_basis_points,t.monthly_credits,t.configured_by,'spending'::text
      FROM membership_tiers t
      WHERE t.enabled AND t.spend_floor_cents IS NOT NULL
        AND NOT EXISTS(SELECT 1 FROM membership_assignments a WHERE a.user_id=account)
        AND NOT EXISTS (SELECT 1 FROM membership_subscriptions s JOIN membership_tiers st ON st.id=s.tier_id
            JOIN membership_subscription_invoices i ON i.subscription_id=s.id
            WHERE s.user_id=account AND s.ended_at IS NULL AND st.enabled AND i.starts_at<=now() AND i.ends_at>now() AND i.replaced_at IS NULL)
        AND t.spend_floor_cents <= (
          SELECT coalesce(sum(o.total_cents - coalesce((SELECT sum(r.amount_cents) FROM commerce_refunds r
              WHERE r.order_id=o.id AND r.status='succeeded'),0)),0)
          FROM commerce_orders o WHERE o.user_id=account AND o.status IN ('paid','fulfilled') AND o.currency='CAD'
        )
      ORDER BY t.priority DESC,t.spend_floor_cents DESC,t.id LIMIT 1
    )
$$;
