CREATE TABLE catalog_product_variants (
    id uuid PRIMARY KEY,
    product_id uuid NOT NULL REFERENCES catalog_products(id),
    name text NOT NULL,
    sku text NOT NULL UNIQUE,
    active boolean NOT NULL DEFAULT true,
    price_cents bigint CHECK (price_cents BETWEEN 0 AND 100000000),
    stock integer NOT NULL CHECK (stock >= 0),
    made_to_order boolean,
    material text,
    color text,
    finish text,
    strength text,
    height_mm integer CHECK (height_mm > 0),
    width_mm integer CHECK (width_mm > 0),
    depth_mm integer CHECK (depth_mm > 0),
    weight_g integer CHECK (weight_g > 0),
    image_url text,
    updated_at timestamptz NOT NULL DEFAULT now()
);
CREATE UNIQUE INDEX catalog_variant_name_idx ON catalog_product_variants (product_id, lower(name));

CREATE VIEW catalog_resolved_variants AS
SELECT v.id, v.product_id, v.name, v.sku, v.active,
       coalesce(v.price_cents, p.price_cents) AS price_cents,
       CASE WHEN v.price_cents IS NULL THEN p.sale_cents END AS sale_cents,
       v.stock, coalesce(v.made_to_order, p.made_to_order) AS made_to_order,
       coalesce(v.material, p.material) AS material,
       coalesce(v.color, p.color) AS color, v.finish, v.strength,
       coalesce(v.height_mm, p.height_mm) AS height_mm,
       coalesce(v.width_mm, p.width_mm) AS width_mm,
       coalesce(v.depth_mm, p.depth_mm) AS depth_mm,
       coalesce(v.weight_g, p.weight_g) AS weight_g,
       coalesce(v.image_url, p.image_url) AS image_url
FROM catalog_product_variants v JOIN catalog_products p ON p.id = v.product_id;
