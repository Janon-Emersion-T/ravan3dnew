ALTER TABLE promotion_codes
    ADD COLUMN stackable boolean NOT NULL DEFAULT false,
    ADD COLUMN stacking_group text CHECK (stacking_group ~ '^[A-Z0-9][A-Z0-9-]{2,31}$'),
    ADD COLUMN stack_priority integer NOT NULL DEFAULT 0 CHECK (stack_priority BETWEEN -1000 AND 1000),
    ADD CHECK (stackable OR stacking_group IS NULL);

ALTER TABLE cart_promotion_codes DROP CONSTRAINT cart_promotion_codes_pkey;
ALTER TABLE cart_promotion_codes ADD PRIMARY KEY (user_id, promotion_id);

ALTER TABLE commerce_promotion_redemptions DROP CONSTRAINT commerce_promotion_redemptions_pkey;
ALTER TABLE commerce_promotion_redemptions ADD PRIMARY KEY (order_id, promotion_id);
