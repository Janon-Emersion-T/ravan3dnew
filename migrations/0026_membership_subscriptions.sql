ALTER TABLE membership_tiers ADD COLUMN stripe_price_id text CHECK (stripe_price_id ~ '^price_[A-Za-z0-9]{1,120}$');
ALTER TABLE membership_tiers ADD COLUMN subscription_cents integer CHECK (subscription_cents BETWEEN 50 AND 9999999);
ALTER TABLE membership_tiers ADD CONSTRAINT subscription_price_pair CHECK ((stripe_price_id IS NULL) = (subscription_cents IS NULL));
CREATE UNIQUE INDEX membership_tiers_remote_price ON membership_tiers(stripe_price_id);

CREATE TABLE membership_subscriptions (
    id uuid PRIMARY KEY,
    user_id uuid NOT NULL REFERENCES users(id),
    tier_id uuid NOT NULL REFERENCES membership_tiers(id),
    price_id text NOT NULL,
    unit_cents integer NOT NULL,
    return_url text NOT NULL,
    checkout_expires_at timestamptz NOT NULL,
    checkout_session text UNIQUE,
    checkout_attempted boolean NOT NULL DEFAULT false,
    stripe_subscription text UNIQUE,
    stripe_customer text,
    ended_at timestamptz,
    cancel_at_period_end boolean NOT NULL DEFAULT false,
    updated_event bigint NOT NULL DEFAULT 0,
    CHECK ((stripe_customer IS NULL) = (stripe_subscription IS NULL))
);

CREATE UNIQUE INDEX membership_one_open_subscription ON membership_subscriptions(user_id) WHERE ended_at IS NULL;

CREATE TABLE membership_subscription_invoices (
    invoice_id text PRIMARY KEY,
    subscription_id uuid NOT NULL REFERENCES membership_subscriptions(id),
    starts_at timestamptz NOT NULL,
    ends_at timestamptz NOT NULL CHECK (ends_at > starts_at),
    paid_cents integer NOT NULL CHECK (paid_cents > 0),
    UNIQUE(subscription_id, starts_at)
);
ALTER TABLE membership_monthly_grants
    ADD COLUMN stripe_invoice text UNIQUE REFERENCES membership_subscription_invoices(invoice_id);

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
                    AND i.starts_at<=now() AND i.ends_at>now())
    UNION ALL
    (
      SELECT t.id,t.name,t.discount_basis_points,t.monthly_credits,t.configured_by,'spending'::text
      FROM membership_tiers t
      WHERE t.enabled AND t.spend_floor_cents IS NOT NULL
        AND NOT EXISTS(SELECT 1 FROM membership_assignments a WHERE a.user_id=account)
        AND NOT EXISTS (SELECT 1 FROM membership_subscriptions s JOIN membership_tiers st ON st.id=s.tier_id
            JOIN membership_subscription_invoices i ON i.subscription_id=s.id
            WHERE s.user_id=account AND s.ended_at IS NULL AND st.enabled AND i.starts_at<=now() AND i.ends_at>now())
        AND t.spend_floor_cents <= (
          SELECT coalesce(sum(o.total_cents - coalesce((SELECT sum(r.amount_cents) FROM commerce_refunds r
              WHERE r.order_id=o.id AND r.status='succeeded'),0)),0)
          FROM commerce_orders o WHERE o.user_id=account AND o.status IN ('paid','fulfilled') AND o.currency='CAD'
        )
      ORDER BY t.priority DESC,t.spend_floor_cents DESC,t.id LIMIT 1
    )
$$;
