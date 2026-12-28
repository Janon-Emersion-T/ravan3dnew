CREATE TABLE studio_professional_digital_conversions (
    request_id uuid PRIMARY KEY REFERENCES studio_design_completions(request_id),
    version_id uuid NOT NULL REFERENCES studio_versions(id),
    requested_by uuid NOT NULL REFERENCES users(id),
    requested_at timestamptz NOT NULL DEFAULT now(),
    approved_by uuid REFERENCES users(id),
    approved_at timestamptz,
    artifact_id uuid REFERENCES studio_files(id),
    CHECK ((approved_by IS NULL)=(approved_at IS NULL) AND (approved_by IS NULL)=(artifact_id IS NULL))
);
CREATE INDEX studio_professional_digital_version ON studio_professional_digital_conversions(version_id);

CREATE VIEW studio_completed_design_versions AS
SELECT DISTINCT r.version_id FROM studio_design_completions c JOIN studio_design_revisions r ON r.id=c.revision_id;

CREATE OR REPLACE VIEW studio_public_digital_catalog AS
SELECT l.id,l.title,l.description,l.version_id,l.revision,d.price_cents,d.license,d.license_terms,
       d.max_downloads,d.entitlement_days,d.membership_discount
FROM studio_public_listings l JOIN studio_digital_policies d ON d.version_id=l.version_id
JOIN studio_versions v ON v.id=d.version_id JOIN studio_projects p ON p.id=v.project_id
WHERE l.published AND p.state<>'deleted' AND d.enabled AND d.artifact_id IS NOT NULL AND btrim(d.license_terms)<>''
  AND (SELECT decision FROM studio_reviews WHERE version_id=v.id ORDER BY id DESC LIMIT 1)='approved'
  AND NOT EXISTS (SELECT 1 FROM studio_completed_design_versions completed WHERE completed.version_id=v.id);
