ALTER TABLE studio_settings
    ADD COLUMN assistant_language text NOT NULL DEFAULT 'auto'
        CHECK (length(assistant_language) BETWEEN 2 AND 24),
    ADD COLUMN assistant_templates jsonb NOT NULL DEFAULT '{}'::jsonb
        CHECK (jsonb_typeof(assistant_templates)='object'),
    ADD COLUMN required_design_questions jsonb NOT NULL DEFAULT '{}'::jsonb
        CHECK (jsonb_typeof(required_design_questions)='object');

ALTER TABLE studio_settings
    ADD COLUMN assistant_project_tokens integer NOT NULL DEFAULT 0
        CHECK (assistant_project_tokens=0 OR assistant_project_tokens BETWEEN 128 AND 10000000),
    ADD COLUMN assistant_output_tokens integer NOT NULL DEFAULT 1800
        CHECK (assistant_output_tokens BETWEEN 128 AND 1800);

ALTER TABLE studio_projects
    ADD COLUMN assistant_token_override integer
        CHECK (assistant_token_override=0 OR assistant_token_override BETWEEN 128 AND 10000000);

ALTER TABLE studio_usage ADD COLUMN assistant_tokens_reserved integer NOT NULL DEFAULT 0
    CHECK (assistant_tokens_reserved BETWEEN 0 AND 21800);
CREATE INDEX studio_usage_assistant_project_tokens ON studio_usage(project_id)
    WHERE provider='openai' AND operation='conversation' AND status<>'released';
