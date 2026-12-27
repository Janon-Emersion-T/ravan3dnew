ALTER TABLE promotion_codes DROP CONSTRAINT promotion_codes_scopes_check;
ALTER TABLE promotion_codes ADD CONSTRAINT promotion_codes_scopes_check
    CHECK (cardinality(scopes) BETWEEN 1 AND 9
        AND scopes <@ ARRAY['catalog','credits','digital','design','customized','manufacturing','generation','regeneration','membership']::text[]
        AND array_position(scopes,NULL) IS NULL);

ALTER TABLE membership_subscriptions
    ADD COLUMN purchase_promotion_codes text,
    ADD COLUMN purchase_promotion_version text,
    ADD COLUMN purchase_discount_cents integer NOT NULL DEFAULT 0 CHECK (purchase_discount_cents>=0),
    ADD COLUMN purchase_promotion_invoice text UNIQUE REFERENCES membership_subscription_invoices(invoice_id),
    ADD CHECK ((purchase_promotion_version IS NULL AND purchase_promotion_codes IS NULL
                AND purchase_discount_cents=0 AND purchase_promotion_invoice IS NULL)
               OR (purchase_promotion_version IS NOT NULL AND purchase_promotion_codes IS NOT NULL));

ALTER TABLE commerce_promotion_redemptions DROP CONSTRAINT commerce_promotion_redemptions_check;
ALTER TABLE commerce_promotion_redemptions
    ADD COLUMN membership_subscription_id uuid REFERENCES membership_subscriptions(id),
    ADD CHECK (num_nonnulls(order_id,studio_job_id,membership_subscription_id)=1);
CREATE UNIQUE INDEX commerce_promotion_redemptions_membership
    ON commerce_promotion_redemptions(membership_subscription_id,promotion_id)
    WHERE membership_subscription_id IS NOT NULL;
