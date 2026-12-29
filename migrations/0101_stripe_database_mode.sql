ALTER TABLE payment_settings ADD COLUMN stripe_mode text
    CHECK (stripe_mode IN ('test', 'live'));

UPDATE payment_settings SET stripe_mode='test'
WHERE stripe_enabled
    OR EXISTS (SELECT 1 FROM commerce_payables)
    OR EXISTS (
        SELECT 1 FROM commerce_orders
        WHERE payment_method='stripe' OR delivery_snapshot->>'stripe_tax_calculation' IS NOT NULL
    )
    OR EXISTS (SELECT 1 FROM membership_subscriptions)
    OR EXISTS (SELECT 1 FROM membership_tiers WHERE stripe_price_id IS NOT NULL)
    OR EXISTS (SELECT 1 FROM delivery_tax_checks)
    OR EXISTS (SELECT 1 FROM stripe_tax_jobs)
    OR EXISTS (SELECT 1 FROM stripe_tax_receipts);
