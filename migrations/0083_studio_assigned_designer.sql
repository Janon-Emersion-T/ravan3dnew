INSERT INTO permissions(name) VALUES ('studio.design.assigned');
INSERT INTO role_permissions
SELECT r.id,p.id FROM roles r CROSS JOIN permissions p
WHERE r.name='Super Admin' AND p.name='studio.design.assigned'
ON CONFLICT DO NOTHING;

WITH designer AS (
    INSERT INTO roles(name,is_staff) VALUES ('Studio Designer',true)
    ON CONFLICT (name) DO NOTHING RETURNING id
)
INSERT INTO role_permissions
SELECT designer.id,p.id FROM designer CROSS JOIN permissions p WHERE p.name='studio.design.assigned';

ALTER TABLE studio_service_requests
    ADD COLUMN assignment_token uuid NOT NULL DEFAULT gen_random_uuid(),
    ADD COLUMN designer_source_version_id uuid,
    ADD FOREIGN KEY (project_id,designer_source_version_id) REFERENCES studio_versions(project_id,id);
CREATE INDEX studio_assigned_design_requests ON studio_service_requests(assigned_to,created_at DESC,id)
WHERE kind='professional' AND assigned_to IS NOT NULL;

CREATE OR REPLACE VIEW studio_removable_versions AS
SELECT v.id
FROM studio_versions v JOIN studio_projects p ON p.id=v.project_id
WHERE p.active_version IS DISTINCT FROM v.id AND v.job_id IS NULL
  AND NOT EXISTS (SELECT 1 FROM studio_versions child WHERE child.project_id=v.project_id AND child.parent_id=v.id)
  AND NOT EXISTS (SELECT 1 FROM studio_reviews r WHERE r.version_id=v.id)
  AND NOT EXISTS (SELECT 1 FROM studio_service_requests s WHERE s.project_id=v.project_id AND (s.version_id=v.id OR s.designer_source_version_id=v.id))
  AND NOT EXISTS (SELECT 1 FROM commerce_order_lines o WHERE o.studio_version_id=v.id)
  AND NOT EXISTS (SELECT 1 FROM studio_digital_policies d WHERE d.version_id=v.id)
  AND NOT EXISTS (SELECT 1 FROM studio_design_revisions r WHERE r.version_id=v.id);
