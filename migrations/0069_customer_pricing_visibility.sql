ALTER TABLE studio_customer_overrides ADD COLUMN pricing_visibility text
    CHECK (pricing_visibility IN ('total','basic','detailed'));

CREATE FUNCTION studio_customer_pricing_visibility(customer uuid) RETURNS text LANGUAGE sql STABLE AS $$
    SELECT coalesce(o.pricing_visibility,s.pricing_visibility)
    FROM studio_settings s LEFT JOIN studio_customer_overrides o ON o.user_id=customer;
$$;
