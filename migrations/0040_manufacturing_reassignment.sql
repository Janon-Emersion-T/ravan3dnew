INSERT INTO permissions(name) VALUES ('manufacturing.reassign');
INSERT INTO role_permissions SELECT r.id,p.id FROM roles r CROSS JOIN permissions p
WHERE r.name='Super Admin' AND p.name='manufacturing.reassign';

ALTER TABLE manufacturing_assignments ADD COLUMN replaces_assignment_id uuid
    UNIQUE REFERENCES manufacturing_assignments(id);
ALTER TABLE manufacturing_assignments ADD COLUMN reassignment_reason text;
ALTER TABLE manufacturing_assignments ADD CHECK (
    (replaces_assignment_id IS NULL AND reassignment_reason IS NULL)
    OR (replaces_assignment_id IS NOT NULL AND replaces_assignment_id<>id
          AND btrim(reassignment_reason)<>'' AND reassignment_reason IS NOT NULL)
);
