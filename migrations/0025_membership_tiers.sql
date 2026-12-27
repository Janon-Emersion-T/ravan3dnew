INSERT INTO permissions(name) VALUES ('memberships.manage');
INSERT INTO role_permissions SELECT r.id,p.id FROM roles r CROSS JOIN permissions p
WHERE r.name='Super Admin' AND p.name='memberships.manage';

CREATE TABLE membership_tiers (
    id uuid PRIMARY KEY,
    name text NOT NULL CHECK (length(btrim(name)) BETWEEN 1 AND 100),
    enabled boolean NOT NULL DEFAULT false,
    priority integer NOT NULL CHECK (priority BETWEEN 0 AND 10000),
    spend_floor_cents bigint CHECK (spend_floor_cents BETWEEN 0 AND 1000000000),
    discount_basis_points integer NOT NULL CHECK (discount_basis_points BETWEEN 0 AND 5000),
    monthly_credits integer NOT NULL CHECK (monthly_credits BETWEEN 0 AND 1000),
    configured_by uuid NOT NULL REFERENCES users(id)
);

CREATE TABLE membership_assignments (
    user_id uuid PRIMARY KEY REFERENCES users(id),
    tier_id uuid NOT NULL REFERENCES membership_tiers(id),
    actor uuid NOT NULL REFERENCES users(id),
    assigned_at timestamptz NOT NULL DEFAULT now()
);

CREATE TABLE membership_monthly_grants (
    user_id uuid NOT NULL REFERENCES users(id),
    month date NOT NULL,
    tier_id uuid NOT NULL REFERENCES membership_tiers(id),
    grant_id uuid NOT NULL UNIQUE REFERENCES studio_credit_grants(id),
    PRIMARY KEY(user_id,month)
);

CREATE FUNCTION effective_membership(account uuid)
RETURNS TABLE(id uuid, name text, discount_basis_points integer, monthly_credits integer, configured_by uuid, source text)
LANGUAGE sql STABLE AS $$
    SELECT t.id,t.name,t.discount_basis_points,t.monthly_credits,t.configured_by,'manual'::text
      FROM membership_assignments a JOIN membership_tiers t ON t.id=a.tier_id
      WHERE a.user_id=account AND t.enabled
    UNION ALL
    (
      SELECT t.id,t.name,t.discount_basis_points,t.monthly_credits,t.configured_by,'spending'::text
      FROM membership_tiers t
      WHERE t.enabled AND t.spend_floor_cents IS NOT NULL
        AND NOT EXISTS(SELECT 1 FROM membership_assignments a WHERE a.user_id=account)
        AND t.spend_floor_cents <= (
          SELECT coalesce(sum(o.total_cents - coalesce((SELECT sum(r.amount_cents) FROM commerce_refunds r
              WHERE r.order_id=o.id AND r.status='succeeded'),0)),0)
          FROM commerce_orders o WHERE o.user_id=account AND o.status IN ('paid','fulfilled') AND o.currency='CAD'
        )
      ORDER BY t.priority DESC,t.spend_floor_cents DESC,t.id LIMIT 1
    )
$$;

CREATE FUNCTION membership_unit_cents(unit_cents bigint, discount_basis_points integer)
RETURNS bigint LANGUAGE sql IMMUTABLE STRICT AS $$
    SELECT round(unit_cents::numeric*(10000-discount_basis_points)/10000)::bigint
$$;
