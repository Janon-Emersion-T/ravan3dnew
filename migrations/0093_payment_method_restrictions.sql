CREATE TABLE commerce_payment_restrictions (
    id uuid PRIMARY KEY,
    method text NOT NULL CHECK (method IN ('stripe','bank_transfer','cash_on_collection')),
    delivery_method text CHECK (delivery_method IN ('collection','shipping','studio_credits','studio_design','studio_digital')),
    line_origin text,
    category_id uuid REFERENCES catalog_categories(id),
    customer_id uuid REFERENCES users(id),
    tier_id uuid REFERENCES membership_tiers(id),
    min_cents bigint CHECK (min_cents >= 0),
    max_cents bigint CHECK (max_cents >= 0),
    includes_digital boolean,
    reason text NOT NULL CHECK (length(reason) BETWEEN 1 AND 500),
    CHECK (min_cents IS NULL OR max_cents IS NULL OR min_cents <= max_cents)
);
CREATE INDEX commerce_payment_restrictions_method ON commerce_payment_restrictions(method);

CREATE FUNCTION commerce_payment_allowed(candidate uuid, requested_method text)
RETURNS boolean LANGUAGE sql STABLE AS $$
    SELECT NOT EXISTS (
        SELECT 1 FROM commerce_payment_restrictions r
        WHERE r.method=coalesce(requested_method,o.payment_method)
          AND (r.delivery_method IS NULL OR r.delivery_method=o.delivery_method)
          AND (r.customer_id IS NULL OR r.customer_id=o.user_id)
          AND (r.tier_id IS NULL OR EXISTS (SELECT 1 FROM effective_membership(o.user_id) m WHERE m.id=r.tier_id))
          AND (r.min_cents IS NULL OR r.min_cents<=o.total_cents)
          AND (r.max_cents IS NULL OR r.max_cents>=o.total_cents)
          AND (r.includes_digital IS NULL OR r.includes_digital=EXISTS (
              SELECT 1 FROM commerce_order_lines l WHERE l.order_id=o.id AND l.origin='studio_digital'
          ))
          AND ((r.line_origin IS NULL AND r.category_id IS NULL) OR EXISTS (
              SELECT 1 FROM commerce_order_lines l LEFT JOIN catalog_products p ON p.id=l.product_id
              WHERE l.order_id=o.id AND (r.line_origin IS NULL OR r.line_origin=l.origin)
                AND (r.category_id IS NULL OR r.category_id=p.category_id)
          ))
    )
    FROM commerce_orders o WHERE o.id=candidate
$$;
