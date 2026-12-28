INSERT INTO permissions(name) VALUES ('commerce.digital.publish');
INSERT INTO role_permissions SELECT r.id,p.id FROM roles r CROSS JOIN permissions p
WHERE r.name='Super Admin' AND p.name='commerce.digital.publish';

CREATE TABLE studio_public_listings (
    id uuid PRIMARY KEY,
    version_id uuid NOT NULL UNIQUE REFERENCES studio_digital_policies(version_id),
    title text NOT NULL CHECK (length(btrim(title)) BETWEEN 1 AND 140),
    description text NOT NULL CHECK (length(description)<=2000),
    published boolean NOT NULL DEFAULT false,
    revision bigint NOT NULL DEFAULT 1,
    actor uuid NOT NULL REFERENCES users(id),
    updated_at timestamptz NOT NULL DEFAULT now()
);
ALTER TABLE studio_digital_sales ADD COLUMN listing_id uuid REFERENCES studio_public_listings(id);

CREATE FUNCTION withdraw_public_listing() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    UPDATE studio_public_listings SET published=false,revision=revision+1,updated_at=now()
    WHERE version_id=NEW.version_id AND published;
    RETURN NEW;
END $$;
CREATE TRIGGER withdraw_changed_deliverable AFTER UPDATE ON studio_digital_policies
    FOR EACH ROW WHEN (OLD.artifact_id IS DISTINCT FROM NEW.artifact_id OR NOT NEW.enabled)
    EXECUTE FUNCTION withdraw_public_listing();
CREATE TRIGGER withdraw_reviewed_listing AFTER INSERT ON studio_reviews
    FOR EACH ROW WHEN (NEW.decision<>'approved') EXECUTE FUNCTION withdraw_public_listing();

CREATE VIEW studio_public_digital_catalog AS
SELECT l.id,l.title,l.description,l.version_id,l.revision,d.price_cents,d.license,d.license_terms,
       d.max_downloads,d.entitlement_days,d.membership_discount
FROM studio_public_listings l JOIN studio_digital_policies d ON d.version_id=l.version_id
JOIN studio_versions v ON v.id=d.version_id JOIN studio_projects p ON p.id=v.project_id
WHERE l.published AND p.state<>'deleted' AND d.enabled AND d.artifact_id IS NOT NULL AND btrim(d.license_terms)<>''
  AND (SELECT decision FROM studio_reviews WHERE version_id=v.id ORDER BY id DESC LIMIT 1)='approved';
