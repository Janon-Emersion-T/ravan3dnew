ALTER TABLE studio_projects ADD COLUMN purged_at timestamptz;

CREATE VIEW studio_removable_versions AS
SELECT v.id
FROM studio_versions v JOIN studio_projects p ON p.id=v.project_id
WHERE p.active_version IS DISTINCT FROM v.id AND v.job_id IS NULL
  AND NOT EXISTS (SELECT 1 FROM studio_versions child WHERE child.project_id=v.project_id AND child.parent_id=v.id)
  AND NOT EXISTS (SELECT 1 FROM studio_reviews r WHERE r.version_id=v.id)
  AND NOT EXISTS (SELECT 1 FROM studio_service_requests s WHERE s.project_id=v.project_id AND s.version_id=v.id)
  AND NOT EXISTS (SELECT 1 FROM commerce_order_lines o WHERE o.studio_version_id=v.id)
  AND NOT EXISTS (SELECT 1 FROM studio_digital_policies d WHERE d.version_id=v.id);
