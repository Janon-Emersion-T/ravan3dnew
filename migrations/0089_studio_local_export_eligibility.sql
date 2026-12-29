CREATE VIEW studio_local_export_versions AS
SELECT v.id
FROM studio_versions v JOIN studio_files f ON f.id=v.file_id AND f.project_id=v.project_id
WHERE f.mime='model/gltf-binary'
  AND (SELECT decision FROM studio_reviews WHERE version_id=v.id ORDER BY id DESC LIMIT 1)='approved'
  AND NOT EXISTS (
      SELECT 1 FROM studio_versions shared
      LEFT JOIN studio_digital_policies policy ON policy.version_id=shared.id
      LEFT JOIN studio_completed_design_versions completed ON completed.version_id=shared.id
      WHERE shared.project_id=v.project_id AND shared.file_id=v.file_id
        AND (completed.version_id IS NOT NULL OR (policy.enabled AND btrim(policy.license_terms)<>''))
  );
