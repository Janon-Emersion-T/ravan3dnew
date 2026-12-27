INSERT INTO permissions(name) VALUES ('manufacturing.portal.manage');
INSERT INTO role_permissions SELECT r.id,p.id FROM roles r CROSS JOIN permissions p
WHERE r.name='Super Admin' AND p.name='manufacturing.portal.manage';

CREATE TABLE manufacturing_partner_accounts (
    user_id uuid PRIMARY KEY REFERENCES users(id),
    partner_id uuid NOT NULL REFERENCES manufacturing_partners(id),
    enabled boolean NOT NULL,
    updated_by uuid NOT NULL REFERENCES users(id),
    updated_at timestamptz NOT NULL DEFAULT now()
);
CREATE INDEX active_manufacturing_partner_accounts ON manufacturing_partner_accounts(partner_id) WHERE enabled;

ALTER TABLE manufacturing_assignments DROP CONSTRAINT manufacturing_assignments_channel_check;
ALTER TABLE manufacturing_assignments ADD CHECK (channel IN ('manual','portal'));
ALTER TABLE manufacturing_assignments ADD COLUMN share_approved_file boolean NOT NULL DEFAULT false;
ALTER TABLE manufacturing_assignments ADD CHECK (NOT share_approved_file OR channel='portal');
CREATE INDEX manufacturing_assignments_portal_offer ON manufacturing_assignments(offer_id) WHERE channel='portal';
