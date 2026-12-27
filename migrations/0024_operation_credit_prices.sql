CREATE TABLE studio_generation_prices (
    user_id uuid REFERENCES users(id),
    operation text NOT NULL CHECK (operation IN ('text','image','multiview','regeneration')),
    credit_units integer NOT NULL CHECK (credit_units BETWEEN 1 AND 100),
    UNIQUE NULLS NOT DISTINCT(user_id,operation)
);
INSERT INTO studio_generation_prices(operation,credit_units) VALUES ('text',1),('image',1),('multiview',1),('regeneration',1);

CREATE TABLE studio_job_credit_allocations (
    job_id uuid NOT NULL REFERENCES studio_jobs(id),
    grant_id uuid NOT NULL REFERENCES studio_credit_grants(id),
    credit_units integer NOT NULL CHECK (credit_units BETWEEN 1 AND 100),
    PRIMARY KEY(job_id,grant_id)
);
CREATE INDEX studio_job_credit_allocations_grant ON studio_job_credit_allocations(grant_id,job_id);
INSERT INTO studio_job_credit_allocations(job_id,grant_id,credit_units)
SELECT id,grant_id,1 FROM studio_jobs WHERE grant_id IS NOT NULL;
