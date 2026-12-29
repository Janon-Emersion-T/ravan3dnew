CREATE TABLE finished_stock_thresholds (
    product_id uuid NOT NULL REFERENCES catalog_products(id),
    variant_id uuid REFERENCES catalog_product_variants(id),
    threshold integer NOT NULL CHECK (threshold>=0),
    actor uuid NOT NULL REFERENCES users(id),
    updated_at timestamptz NOT NULL DEFAULT now(),
    UNIQUE NULLS NOT DISTINCT (product_id,variant_id)
);
