ALTER TABLE delivery_policy ADD COLUMN stripe_tax_check boolean NOT NULL DEFAULT false,
    ADD COLUMN stripe_product_tax_code text CHECK (stripe_product_tax_code ~ '^txcd_[0-9]{8}$'),
    ADD COLUMN stripe_shipping_tax_code text CHECK (stripe_shipping_tax_code ~ '^txcd_[0-9]{8}$');
ALTER TABLE delivery_policy ADD CHECK (NOT stripe_tax_check OR (stripe_product_tax_code IS NOT NULL AND stripe_shipping_tax_code IS NOT NULL));

CREATE TABLE delivery_tax_checks (
    user_id uuid NOT NULL REFERENCES users(id),
    quote_version text NOT NULL,
    provider_calculation text NOT NULL,
    expires_at timestamptz NOT NULL,
    PRIMARY KEY(user_id,quote_version)
);
CREATE INDEX delivery_tax_checks_expiry ON delivery_tax_checks(expires_at);

CREATE TABLE delivery_tax_rate_limits (
    user_id uuid NOT NULL REFERENCES users(id),
    bucket timestamptz NOT NULL,
    attempts integer NOT NULL DEFAULT 1,
    PRIMARY KEY(user_id,bucket)
);
