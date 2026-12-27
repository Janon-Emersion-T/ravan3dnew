INSERT INTO permissions(name) VALUES ('manufacturing.finance.manage');
INSERT INTO role_permissions SELECT r.id,p.id FROM roles r CROSS JOIN permissions p
WHERE r.name='Super Admin' AND p.name='manufacturing.finance.manage';

CREATE TABLE manufacturing_partner_invoices (
    id uuid PRIMARY KEY,
    assignment_id uuid NOT NULL REFERENCES manufacturing_assignments(id),
    partner_id uuid NOT NULL REFERENCES manufacturing_partners(id),
    reference text NOT NULL CHECK (length(reference) BETWEEN 1 AND 100),
    charges jsonb NOT NULL,
    total_cents bigint NOT NULL CHECK (total_cents BETWEEN 1 AND 100000000),
    note text NOT NULL,
    actor uuid NOT NULL REFERENCES users(id),
    created_at timestamptz NOT NULL DEFAULT now(),
    state text NOT NULL DEFAULT 'submitted' CHECK (state IN ('submitted','approved','disputed','rejected')),
    decision_note text NOT NULL DEFAULT ''
);
CREATE INDEX manufacturing_partner_invoices_assignment ON manufacturing_partner_invoices(assignment_id,created_at);
CREATE UNIQUE INDEX manufacturing_partner_invoices_reference ON manufacturing_partner_invoices(partner_id,lower(reference));

CREATE TABLE manufacturing_invoice_settlements (
    id uuid PRIMARY KEY,
    invoice_id uuid NOT NULL REFERENCES manufacturing_partner_invoices(id),
    kind text NOT NULL CHECK (kind IN ('payment','credit')),
    reference text NOT NULL CHECK (length(reference) BETWEEN 1 AND 100),
    amount_cents bigint NOT NULL CHECK (amount_cents BETWEEN 1 AND 100000000),
    effective_on date NOT NULL,
    note text NOT NULL,
    actor uuid NOT NULL REFERENCES users(id),
    created_at timestamptz NOT NULL DEFAULT now()
);
CREATE UNIQUE INDEX manufacturing_invoice_settlements_reference
ON manufacturing_invoice_settlements(invoice_id,kind,lower(reference));
