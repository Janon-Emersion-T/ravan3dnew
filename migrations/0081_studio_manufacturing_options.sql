CREATE TABLE studio_color_swatches (
    id uuid PRIMARY KEY,
    label text NOT NULL CHECK (char_length(label) BETWEEN 1 AND 80),
    hex text NOT NULL CHECK (hex ~ '^#[0-9a-f]{6}$'),
    enabled boolean NOT NULL DEFAULT true
);
CREATE UNIQUE INDEX studio_color_swatch_label ON studio_color_swatches(lower(label));

CREATE TABLE studio_production_profiles (
    id uuid PRIMARY KEY,
    material text NOT NULL REFERENCES studio_materials(name),
    technology text NOT NULL CHECK (char_length(technology) BETWEEN 1 AND 80),
    specification text NOT NULL CHECK (char_length(specification) BETWEEN 1 AND 1200),
    material_premium_cents integer NOT NULL CHECK (material_premium_cents BETWEEN 0 AND 1000000),
    max_colors integer NOT NULL CHECK (max_colors BETWEEN 1 AND 8),
    enabled boolean NOT NULL,
    revision bigint NOT NULL DEFAULT 1 CHECK (revision>0)
);
CREATE UNIQUE INDEX studio_production_profile_material_technology
    ON studio_production_profiles(material,lower(technology));

CREATE TABLE studio_profile_colors (
    profile_id uuid NOT NULL REFERENCES studio_production_profiles(id),
    swatch_id uuid NOT NULL REFERENCES studio_color_swatches(id),
    premium_cents integer NOT NULL CHECK (premium_cents BETWEEN 0 AND 1000000),
    PRIMARY KEY (profile_id,swatch_id)
);
CREATE TABLE studio_profile_finishes (
    profile_id uuid NOT NULL REFERENCES studio_production_profiles(id),
    label text NOT NULL CHECK (char_length(label) BETWEEN 1 AND 80),
    premium_cents integer NOT NULL CHECK (premium_cents BETWEEN 0 AND 1000000),
    PRIMARY KEY (profile_id,label)
);
CREATE TABLE studio_manufacturing_selections (
    project_id uuid NOT NULL,
    version_id uuid NOT NULL,
    profile_id uuid NOT NULL REFERENCES studio_production_profiles(id),
    snapshot jsonb NOT NULL CHECK (jsonb_typeof(snapshot)='object'),
    updated_at timestamptz NOT NULL DEFAULT now(),
    PRIMARY KEY (project_id,version_id),
    FOREIGN KEY (project_id,version_id) REFERENCES studio_versions(project_id,id) ON DELETE CASCADE
);
