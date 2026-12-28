ALTER TABLE studio_jobs DROP CONSTRAINT studio_jobs_operation_check;
ALTER TABLE studio_jobs ADD CHECK
    (operation IN ('text','image','multiview','retopology','texturing','format_conversion',
                   'smart_uv','print_check','print_repair','mesh_segmentation','mesh_completion'));

ALTER TABLE studio_generation_prices DROP CONSTRAINT studio_generation_prices_operation_check;
ALTER TABLE studio_generation_prices ADD CHECK
    (operation IN ('text','image','multiview','regeneration','retopology','texturing','format_conversion',
                   'smart_uv','print_repair','mesh_segmentation','mesh_completion'));

ALTER TABLE studio_providers
    ADD COLUMN mesh_segmentation_enabled boolean NOT NULL DEFAULT false,
    ADD COLUMN mesh_completion_enabled boolean NOT NULL DEFAULT false;
