ALTER TABLE studio_settings ADD COLUMN generation_mode text NOT NULL DEFAULT 'manual'
    CHECK (generation_mode IN ('manual','hybrid','automatic'));
ALTER TABLE studio_projects ADD COLUMN generation_opt_in boolean NOT NULL DEFAULT false;
