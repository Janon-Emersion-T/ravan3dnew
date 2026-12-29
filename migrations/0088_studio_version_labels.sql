ALTER TABLE studio_versions
    ADD COLUMN display_name text NOT NULL DEFAULT '' CHECK (char_length(display_name)<=120),
    ADD COLUMN description text NOT NULL DEFAULT '' CHECK (char_length(description)<=1200),
    ADD COLUMN metadata_revision bigint NOT NULL DEFAULT 0 CHECK (metadata_revision>=0);
