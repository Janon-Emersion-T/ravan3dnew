ALTER TABLE promotion_codes DROP CONSTRAINT promotion_codes_scopes_check;
ALTER TABLE promotion_codes ADD CONSTRAINT promotion_codes_scopes_check
    CHECK (cardinality(scopes) BETWEEN 1 AND 8
        AND scopes <@ ARRAY['catalog','credits','digital','design','customized','manufacturing','generation','regeneration']::text[]
        AND array_position(scopes,NULL) IS NULL);
ALTER TABLE promotion_codes ADD CONSTRAINT promotion_generation_units_check
    CHECK (NOT (scopes && ARRAY['generation','regeneration']::text[])
        OR (scopes <@ ARRAY['generation','regeneration']::text[]
            AND (kind='percent' OR (kind='fixed' AND amount<=100))));

ALTER TABLE studio_jobs ADD COLUMN uses_free_allowance boolean NOT NULL DEFAULT true;
UPDATE studio_jobs SET uses_free_allowance=false WHERE grant_id IS NOT NULL;
ALTER TABLE studio_jobs ADD CHECK (NOT uses_free_allowance OR grant_id IS NULL);

ALTER TABLE commerce_promotion_redemptions DROP CONSTRAINT commerce_promotion_redemptions_pkey;
ALTER TABLE commerce_promotion_redemptions ALTER COLUMN order_id DROP NOT NULL;
ALTER TABLE commerce_promotion_redemptions
    ADD COLUMN id uuid PRIMARY KEY DEFAULT gen_random_uuid(),
    ADD COLUMN studio_job_id uuid REFERENCES studio_jobs(id),
    ADD CHECK (num_nonnulls(order_id,studio_job_id)=1);
CREATE UNIQUE INDEX commerce_promotion_redemptions_order
    ON commerce_promotion_redemptions(order_id,promotion_id) WHERE order_id IS NOT NULL;
CREATE UNIQUE INDEX commerce_promotion_redemptions_job
    ON commerce_promotion_redemptions(studio_job_id,promotion_id) WHERE studio_job_id IS NOT NULL;
