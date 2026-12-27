ALTER TABLE studio_credit_tax_rules RENAME TO studio_service_tax_rules;
ALTER TABLE studio_service_tax_rules ADD COLUMN service text NOT NULL DEFAULT 'credits'
    CHECK (service IN ('credits','design'));
ALTER TABLE studio_service_tax_rules DROP CONSTRAINT studio_credit_tax_rules_pkey,
    ADD PRIMARY KEY(service,province);

ALTER TABLE studio_quotes ADD COLUMN deposit_cents bigint NOT NULL DEFAULT 0
    CHECK (deposit_cents=0 OR (deposit_cents>0 AND deposit_cents<amount_cents));

ALTER TABLE commerce_orders DROP CONSTRAINT commerce_orders_studio_quote_id_key;
ALTER TABLE commerce_orders ADD COLUMN design_stage text CHECK (design_stage IN ('full','deposit','balance')),
    ADD COLUMN design_snapshot jsonb;
CREATE UNIQUE INDEX commerce_orders_manufacturing_quote ON commerce_orders(studio_quote_id)
    WHERE studio_quote_id IS NOT NULL AND design_stage IS NULL;
CREATE UNIQUE INDEX commerce_orders_active_design_stage ON commerce_orders(studio_quote_id,design_stage)
    WHERE design_stage IS NOT NULL AND status NOT IN ('expired','cancelled');

ALTER TABLE commerce_orders DROP CONSTRAINT commerce_orders_channel_check;
ALTER TABLE commerce_orders ADD CONSTRAINT commerce_orders_channel_check CHECK (
    (delivery_method='collection' AND delivery_snapshot IS NULL AND shipping_cents=0 AND payment_method IN ('cash_on_collection','stripe'))
    OR (delivery_method='shipping' AND delivery_snapshot IS NOT NULL AND jsonb_typeof(delivery_snapshot)='object' AND payment_method IN ('bank_transfer','stripe'))
    OR (delivery_method='studio_credits' AND delivery_snapshot IS NULL AND shipping_cents=0 AND payment_method IN ('bank_transfer','stripe')
        AND catalog_request_id IS NULL AND studio_quote_id IS NULL)
    OR (delivery_method='studio_design' AND shipping_cents=0 AND delivery_snapshot IS NULL AND payment_method IN ('bank_transfer','stripe')
        AND catalog_request_id IS NULL AND studio_quote_id IS NOT NULL)
);
ALTER TABLE commerce_orders ADD CHECK (
    (delivery_method='studio_design' AND design_stage IS NOT NULL AND design_snapshot IS NOT NULL AND jsonb_typeof(design_snapshot)='object')
    OR (delivery_method<>'studio_design' AND design_stage IS NULL AND design_snapshot IS NULL)
);

ALTER TABLE commerce_order_lines DROP CONSTRAINT commerce_order_lines_origin_check;
ALTER TABLE commerce_order_lines ADD CONSTRAINT commerce_order_lines_origin_check CHECK (
    (origin IN ('catalog_product','catalog_variant') AND product_id IS NOT NULL AND studio_version_id IS NULL)
    OR (origin='catalog_customized' AND product_id IS NOT NULL AND studio_version_id IS NULL AND NOT stock_reserved)
    OR (origin='studio_model' AND product_id IS NULL AND variant_id IS NULL AND studio_version_id IS NOT NULL AND NOT stock_reserved)
    OR (origin IN ('studio_credits','studio_design') AND product_id IS NULL AND variant_id IS NULL AND studio_version_id IS NULL AND NOT stock_reserved)
);
