ALTER TABLE promotion_codes DROP CONSTRAINT promotion_codes_scopes_check;
ALTER TABLE promotion_codes ADD CONSTRAINT promotion_codes_scopes_check
    CHECK (cardinality(scopes) BETWEEN 1 AND 6
        AND scopes <@ ARRAY['catalog','credits','digital','design','customized','manufacturing']::text[]
        AND array_position(scopes,NULL) IS NULL);
