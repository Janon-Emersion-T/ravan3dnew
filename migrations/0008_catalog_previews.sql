CREATE TABLE catalog_preview_models (
    product_id uuid PRIMARY KEY REFERENCES catalog_products(id),
    contents bytea NOT NULL CHECK (octet_length(contents) BETWEEN 20 AND 12582912),
    uploaded_at timestamptz NOT NULL DEFAULT now()
);
