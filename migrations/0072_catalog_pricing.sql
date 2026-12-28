INSERT INTO permissions(name) VALUES ('catalog.pricing.manage');
INSERT INTO role_permissions SELECT r.id,p.id FROM roles r CROSS JOIN permissions p
WHERE r.name='Super Admin' AND p.name='catalog.pricing.manage';

CREATE TABLE catalog_retail_policy (
    product_id uuid NOT NULL REFERENCES catalog_products(id),
    variant_id uuid REFERENCES catalog_product_variants(id),
    revision bigint NOT NULL,
    inputs jsonb NOT NULL,
    retail_cents bigint NOT NULL CHECK (retail_cents BETWEEN 0 AND 100000000),
    floor_cents bigint NOT NULL CHECK (floor_cents BETWEEN 0 AND retail_cents),
    membership_discount boolean NOT NULL,
    UNIQUE NULLS NOT DISTINCT(product_id,variant_id)
);

CREATE VIEW catalog_live_base AS
SELECT p.id AS product_id,NULL::uuid AS variant_id,coalesce(r.retail_cents,p.price_cents) AS price_cents,
       CASE WHEN r.revision IS NULL THEN p.sale_cents END AS sale_cents,
       coalesce(r.floor_cents,0) AS floor_cents,coalesce(r.membership_discount,true) AS membership_discount
FROM catalog_products p LEFT JOIN catalog_retail_policy r ON r.product_id=p.id AND r.variant_id IS NULL
;
CREATE VIEW catalog_live_prices AS
SELECT * FROM catalog_live_base
UNION ALL
SELECT v.product_id,v.id,coalesce(r.retail_cents,CASE WHEN v.price_cents IS NOT NULL THEN greatest(v.price_cents,p.floor_cents) END,p.price_cents),
       CASE WHEN r.revision IS NULL AND v.price_cents IS NULL THEN p.sale_cents END,
       coalesce(r.floor_cents,p.floor_cents),coalesce(r.membership_discount,p.membership_discount)
FROM catalog_product_variants v JOIN catalog_live_base p ON p.product_id=v.product_id
LEFT JOIN catalog_retail_policy r ON r.product_id=v.product_id AND r.variant_id=v.id;

ALTER VIEW catalog_sellable_offers RENAME TO catalog_base_offers;
CREATE VIEW catalog_sellable_offers AS
SELECT o.product_id,o.variant_id,o.slug,o.name,o.variant_name,o.sku,
       greatest(coalesce(p.sale_cents,p.price_cents),p.floor_cents) AS unit_cents,
       o.stock,o.made_to_order,o.material,o.color,o.finish,o.strength,o.height_mm,o.width_mm,o.depth_mm,o.weight_g,
       p.floor_cents,p.membership_discount
FROM catalog_base_offers o JOIN catalog_live_prices p ON p.product_id=o.product_id
    AND p.variant_id IS NOT DISTINCT FROM o.variant_id;

ALTER TABLE catalog_customization_requests ADD COLUMN quote_floor_cents bigint NOT NULL DEFAULT 0
    CHECK (quote_floor_cents>=0 AND (quoted_cents IS NULL OR quoted_cents>=quote_floor_cents));
