ALTER TABLE studio_files DROP CONSTRAINT studio_files_kind_check;
ALTER TABLE studio_files ADD CHECK (kind IN ('reference','uploaded','generated','design','digital_deliverable'));
ALTER TABLE studio_digital_policies ADD COLUMN artifact_id uuid REFERENCES studio_files(id),
    ADD COLUMN license_terms text NOT NULL DEFAULT '' CHECK (length(license_terms)<=4000);

ALTER TABLE studio_service_tax_rules DROP CONSTRAINT studio_service_tax_rules_service_check;
ALTER TABLE studio_service_tax_rules ADD CHECK (service IN ('credits','design','digital'));

ALTER TABLE commerce_orders DROP CONSTRAINT commerce_orders_channel_check;
ALTER TABLE commerce_orders ADD CONSTRAINT commerce_orders_channel_check CHECK (
    (delivery_method='collection' AND delivery_snapshot IS NULL AND shipping_cents=0 AND payment_method IN ('cash_on_collection','stripe'))
    OR (delivery_method='shipping' AND delivery_snapshot IS NOT NULL AND jsonb_typeof(delivery_snapshot)='object' AND payment_method IN ('bank_transfer','stripe'))
    OR (delivery_method IN ('studio_credits','studio_digital') AND delivery_snapshot IS NULL AND shipping_cents=0
        AND payment_method IN ('bank_transfer','stripe') AND catalog_request_id IS NULL AND studio_quote_id IS NULL)
    OR (delivery_method='studio_design' AND shipping_cents=0 AND delivery_snapshot IS NULL AND payment_method IN ('bank_transfer','stripe')
        AND catalog_request_id IS NULL AND studio_quote_id IS NOT NULL)
);

ALTER TABLE commerce_order_lines DROP CONSTRAINT commerce_order_lines_origin_check;
ALTER TABLE commerce_order_lines ADD CONSTRAINT commerce_order_lines_origin_check CHECK (
    (origin IN ('catalog_product','catalog_variant') AND product_id IS NOT NULL AND studio_version_id IS NULL)
    OR (origin='catalog_customized' AND product_id IS NOT NULL AND studio_version_id IS NULL AND NOT stock_reserved)
    OR (origin IN ('studio_model','studio_digital') AND product_id IS NULL AND variant_id IS NULL AND studio_version_id IS NOT NULL AND NOT stock_reserved)
    OR (origin IN ('studio_credits','studio_design') AND product_id IS NULL AND variant_id IS NULL AND studio_version_id IS NULL AND NOT stock_reserved)
);

CREATE TABLE studio_digital_sales (
    order_id uuid PRIMARY KEY REFERENCES commerce_orders(id),
    version_id uuid NOT NULL REFERENCES studio_versions(id),
    artifact_id uuid NOT NULL REFERENCES studio_files(id),
    license text NOT NULL CHECK (license IN ('personal','commercial')),
    license_terms text NOT NULL CHECK (length(btrim(license_terms)) BETWEEN 1 AND 4000),
    max_downloads integer NOT NULL CHECK (max_downloads BETWEEN 1 AND 100),
    entitlement_days integer NOT NULL CHECK (entitlement_days BETWEEN 1 AND 3650),
    billing_snapshot jsonb NOT NULL CHECK (jsonb_typeof(billing_snapshot)='object'),
    activated_at timestamptz,
    expires_at timestamptz,
    revoked_at timestamptz,
    downloads integer NOT NULL DEFAULT 0 CHECK (downloads>=0 AND downloads<=max_downloads),
    CHECK ((activated_at IS NULL) = (expires_at IS NULL))
);
CREATE INDEX studio_digital_sales_version ON studio_digital_sales(version_id,artifact_id);
