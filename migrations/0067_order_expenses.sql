INSERT INTO permissions(name) VALUES ('commerce.finance.cost.manage');
INSERT INTO role_permissions SELECT r.id,p.id FROM roles r CROSS JOIN permissions p
WHERE r.name='Super Admin' AND p.name='commerce.finance.cost.manage';

CREATE TABLE commerce_order_expenses (
    id uuid PRIMARY KEY,
    order_id uuid NOT NULL REFERENCES commerce_orders(id),
    kind text NOT NULL CHECK (kind IN ('packaging','shipping','processing','design','other')),
    source_reference text NOT NULL CHECK (length(source_reference) BETWEEN 1 AND 140),
    effective_on date NOT NULL,
    amount_cents bigint NOT NULL CHECK (amount_cents BETWEEN -100000000 AND 100000000 AND amount_cents<>0),
    note text NOT NULL CHECK (length(note) BETWEEN 1 AND 1000),
    reverses uuid UNIQUE REFERENCES commerce_order_expenses(id),
    actor uuid NOT NULL REFERENCES users(id),
    recorded_at timestamptz NOT NULL DEFAULT now(),
    CHECK ((reverses IS NULL AND amount_cents>0) OR (reverses IS NOT NULL AND amount_cents<0))
);
CREATE UNIQUE INDEX commerce_expense_source ON commerce_order_expenses(kind, lower(source_reference)) WHERE reverses IS NULL;
CREATE INDEX commerce_expense_order ON commerce_order_expenses(order_id,effective_on,id);
CREATE INDEX commerce_expense_effective_on ON commerce_order_expenses(effective_on);

CREATE FUNCTION deny_commerce_expense_edit() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    RAISE EXCEPTION 'Recorded order expenses require a reversal';
END
$$;
CREATE TRIGGER commerce_order_expense_immutable BEFORE UPDATE OR DELETE ON commerce_order_expenses
    FOR EACH ROW EXECUTE FUNCTION deny_commerce_expense_edit();

ALTER VIEW commerce_financial_activity RENAME TO commerce_financial_source_activity;
CREATE VIEW commerce_financial_activity AS
SELECT * FROM commerce_financial_source_activity
UNION ALL
SELECT 'order_expense',e.kind,e.id::text,e.effective_on::timestamp AT TIME ZONE 'UTC',o.user_id,NULL::uuid,'CAD',
       e.amount_cents::numeric*10000,NULL::numeric,NULL::numeric,'expense effective date'
FROM commerce_order_expenses e JOIN commerce_orders o ON o.id=e.order_id;
