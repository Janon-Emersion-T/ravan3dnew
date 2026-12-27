ALTER TABLE promotion_codes ADD COLUMN scopes text[] NOT NULL DEFAULT ARRAY['catalog']::text[]
    CHECK (cardinality(scopes) BETWEEN 1 AND 3 AND scopes <@ ARRAY['catalog','credits','digital']::text[]
        AND array_position(scopes,NULL) IS NULL);
ALTER TABLE promotion_codes ADD COLUMN refund_restores_use boolean NOT NULL DEFAULT false;
ALTER TABLE promotion_codes ADD CHECK ((product_id IS NULL AND kind<>'free_shipping') OR scopes=ARRAY['catalog']::text[]);
