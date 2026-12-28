INSERT INTO permissions(name) VALUES ('commerce.pricing.manage');
INSERT INTO role_permissions SELECT r.id,p.id FROM roles r CROSS JOIN permissions p
WHERE r.name='Super Admin' AND p.name='commerce.pricing.manage';

ALTER TABLE studio_quotes ADD COLUMN price_floor_cents bigint NOT NULL DEFAULT 0
    CHECK (price_floor_cents BETWEEN 0 AND amount_cents);
ALTER TABLE studio_credit_packages ADD COLUMN price_floor_cents bigint NOT NULL DEFAULT 0
    CHECK (price_floor_cents BETWEEN 0 AND price_cents),
    ADD COLUMN membership_discount boolean NOT NULL DEFAULT false;
ALTER TABLE studio_digital_policies ADD COLUMN price_floor_cents bigint NOT NULL DEFAULT 0
    CHECK (price_floor_cents BETWEEN 0 AND price_cents),
    ADD COLUMN membership_discount boolean NOT NULL DEFAULT false;
ALTER TABLE membership_tiers ADD COLUMN price_floor_cents integer NOT NULL DEFAULT 0
    CHECK (price_floor_cents BETWEEN 0 AND coalesce(subscription_cents,0));
