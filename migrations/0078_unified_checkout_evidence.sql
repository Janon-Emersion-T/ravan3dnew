ALTER TABLE commerce_orders ADD COLUMN unified_checkout_version text,
    ADD COLUMN checkout_tax_evidence jsonb;
ALTER TABLE commerce_order_lines ADD COLUMN checkout_tax_evidence jsonb;
