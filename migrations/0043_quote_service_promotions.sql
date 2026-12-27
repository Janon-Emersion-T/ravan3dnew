ALTER TABLE promotion_codes DROP CONSTRAINT promotion_codes_scopes_check;
ALTER TABLE promotion_codes ADD CONSTRAINT promotion_codes_scopes_check
    CHECK (cardinality(scopes) BETWEEN 1 AND 5
        AND scopes <@ ARRAY['catalog','credits','digital','design','customized']::text[]
        AND array_position(scopes,NULL) IS NULL);
