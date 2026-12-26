ALTER TABLE studio_settings ADD COLUMN additional_safety_terms text NOT NULL DEFAULT '' CHECK (octet_length(additional_safety_terms)<=2000);
ALTER TABLE studio_settings ADD COLUMN suggested_prompts text NOT NULL DEFAULT
'Design a desk phone stand
Make room for a charging cable
Help choose a material' CHECK (octet_length(suggested_prompts)<=2000);

CREATE TABLE studio_customer_preferences (
    user_id uuid PRIMARY KEY REFERENCES users(id),
    completion_email boolean NOT NULL DEFAULT true,
    failure_email boolean NOT NULL DEFAULT true,
    updated_at timestamptz NOT NULL DEFAULT now()
);
