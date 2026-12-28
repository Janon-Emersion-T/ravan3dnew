ALTER TABLE studio_customer_overrides
    ADD COLUMN generations_per_project integer CHECK (generations_per_project BETWEEN 0 AND 100),
    ADD COLUMN model_jobs_per_day integer CHECK (model_jobs_per_day BETWEEN 0 AND 100),
    ADD COLUMN conversations_per_day integer CHECK (conversations_per_day BETWEEN 0 AND 100);
