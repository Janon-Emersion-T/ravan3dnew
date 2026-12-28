ALTER TABLE studio_jobs DROP CONSTRAINT studio_jobs_operation_check;
ALTER TABLE studio_jobs ADD CHECK
    (operation IN ('text','image','multiview','retopology','texturing','format_conversion'));

ALTER TABLE studio_generation_prices DROP CONSTRAINT studio_generation_prices_operation_check;
ALTER TABLE studio_generation_prices ADD CHECK
    (operation IN ('text','image','multiview','regeneration','retopology','texturing','format_conversion'));

ALTER TABLE studio_providers ADD COLUMN format_conversion_enabled boolean NOT NULL DEFAULT false;

CREATE TABLE studio_conversion_outputs (
    project_id uuid NOT NULL,
    version_id uuid PRIMARY KEY,
    file_id uuid NOT NULL UNIQUE,
    FOREIGN KEY (project_id,version_id) REFERENCES studio_versions(project_id,id) ON DELETE CASCADE,
    FOREIGN KEY (project_id,file_id) REFERENCES studio_files(project_id,id)
);
