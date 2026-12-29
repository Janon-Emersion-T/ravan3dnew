ALTER TABLE studio_settings ADD COLUMN required_design_questions_by_method jsonb NOT NULL DEFAULT '{}'
CHECK (jsonb_typeof(required_design_questions_by_method)='object');
