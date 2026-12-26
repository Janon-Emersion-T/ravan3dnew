ALTER TABLE catalog_customization_requests ADD COLUMN quote_expires_at timestamptz;

ALTER TABLE commerce_orders ADD COLUMN catalog_request_id uuid,
    ADD FOREIGN KEY(user_id,catalog_request_id) REFERENCES catalog_customization_requests(user_id,id),
    ADD CHECK (catalog_request_id IS NULL OR studio_quote_id IS NULL);
CREATE UNIQUE INDEX commerce_orders_catalog_request ON commerce_orders(user_id,catalog_request_id)
WHERE catalog_request_id IS NOT NULL;

ALTER TABLE commerce_order_lines DROP CONSTRAINT commerce_order_lines_origin_check;
ALTER TABLE commerce_order_lines ADD CHECK (
    (origin IN ('catalog_product','catalog_variant') AND product_id IS NOT NULL AND studio_version_id IS NULL)
    OR (origin='catalog_customized' AND product_id IS NOT NULL AND studio_version_id IS NULL AND NOT stock_reserved)
    OR (origin='studio_model' AND product_id IS NULL AND variant_id IS NULL AND studio_version_id IS NOT NULL AND NOT stock_reserved)
);
