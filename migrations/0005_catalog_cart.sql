CREATE TABLE cart_lines (
    id uuid PRIMARY KEY,
    user_id uuid NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    product_id uuid NOT NULL REFERENCES catalog_products(id),
    variant_id uuid REFERENCES catalog_product_variants(id),
    quantity integer NOT NULL CHECK (quantity BETWEEN 1 AND 99),
    updated_at timestamptz NOT NULL DEFAULT now(),
    UNIQUE NULLS NOT DISTINCT (user_id, product_id, variant_id)
);

CREATE VIEW catalog_sellable_offers AS
SELECT p.id AS product_id, NULL::uuid AS variant_id, p.slug, p.name,
       NULL::text AS variant_name, p.sku, coalesce(p.sale_cents, p.price_cents) AS unit_cents,
       p.stock, p.made_to_order, p.material, p.color,
       NULL::text AS finish, NULL::text AS strength, p.height_mm, p.width_mm, p.depth_mm, p.weight_g
FROM catalog_products p JOIN catalog_categories c ON c.id = p.category_id
WHERE p.published AND c.active
UNION ALL
SELECT p.id, v.id, p.slug, p.name,
       v.name, v.sku, coalesce(v.sale_cents, v.price_cents),
       v.stock, v.made_to_order, v.material, v.color,
       v.finish, v.strength, v.height_mm, v.width_mm, v.depth_mm, v.weight_g
FROM catalog_resolved_variants v
JOIN catalog_products p ON p.id = v.product_id
JOIN catalog_categories c ON c.id = p.category_id
WHERE p.published AND c.active AND v.active;
