ALTER TABLE studio_jobs DROP CONSTRAINT studio_jobs_operation_check;
ALTER TABLE studio_jobs ADD CHECK (operation IN ('text','image','multiview','retopology','texturing'));

ALTER TABLE studio_generation_prices DROP CONSTRAINT studio_generation_prices_operation_check;
ALTER TABLE studio_generation_prices ADD CHECK
    (operation IN ('text','image','multiview','regeneration','retopology','texturing'));

ALTER TABLE studio_providers
    ADD COLUMN retopology_enabled boolean NOT NULL DEFAULT false,
    ADD COLUMN texturing_enabled boolean NOT NULL DEFAULT false;

ALTER TABLE promotion_codes DROP CONSTRAINT promotion_codes_scopes_check;
ALTER TABLE promotion_codes DROP CONSTRAINT promotion_generation_units_check;
ALTER TABLE promotion_codes ADD CONSTRAINT promotion_codes_scopes_check
    CHECK (cardinality(scopes) BETWEEN 1 AND 10
        AND scopes <@ ARRAY['catalog','credits','digital','design','customized','manufacturing','generation','regeneration','membership','processing']::text[]
        AND array_position(scopes,NULL) IS NULL);
ALTER TABLE promotion_codes ADD CONSTRAINT promotion_generation_units_check
    CHECK (NOT (scopes && ARRAY['generation','regeneration','processing']::text[])
        OR (scopes <@ ARRAY['generation','regeneration','processing']::text[]
            AND (kind='percent' OR (kind='fixed' AND amount<=100))));
