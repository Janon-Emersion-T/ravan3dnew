CREATE TABLE commerce_shared_expenses (
    id uuid PRIMARY KEY,
    previous uuid UNIQUE REFERENCES commerce_shared_expenses(id),
    usage_id uuid REFERENCES studio_usage(id),
    project_id uuid NOT NULL REFERENCES studio_projects(id),
    kind text NOT NULL CHECK (kind IN ('ai','design')),
    reference text NOT NULL,
    original_amount text NOT NULL CHECK (original_amount ~ '^[0-9]{1,12}(\.[0-9]{1,6})?$'),
    currency text NOT NULL CHECK (currency ~ '^[A-Z]{3}$'),
    rate numeric CHECK (rate>0),
    rate_source text,
    rate_on date,
    cad_cents bigint GENERATED ALWAYS AS (round(original_amount::numeric * coalesce(rate,1) * 100)) STORED,
    allocations jsonb NOT NULL,
    note text NOT NULL,
    actor uuid NOT NULL REFERENCES users(id),
    recorded_at timestamptz NOT NULL DEFAULT now(),
    CHECK ((kind='ai')=(usage_id IS NOT NULL)),
    CHECK (CASE WHEN currency='CAD' THEN rate IS NULL AND rate_source IS NULL AND rate_on IS NULL
                ELSE rate IS NOT NULL AND rate_source IS NOT NULL AND rate_on IS NOT NULL END)
);
CREATE UNIQUE INDEX shared_provider_source ON commerce_shared_expenses(usage_id) WHERE previous IS NULL;
CREATE UNIQUE INDEX shared_design_source ON commerce_shared_expenses(lower(reference)) WHERE previous IS NULL AND kind='design';
CREATE INDEX shared_project ON commerce_shared_expenses(project_id);
CREATE TRIGGER shared_expense_immutable BEFORE UPDATE OR DELETE ON commerce_shared_expenses
    FOR EACH ROW EXECUTE FUNCTION deny_commerce_expense_edit();

-- Reserve a design invoice reference across both entry points, including concurrent posts.
CREATE TABLE commerce_design_references (reference text PRIMARY KEY);
INSERT INTO commerce_design_references
SELECT lower(source_reference) FROM commerce_order_expenses WHERE kind='design' AND reverses IS NULL;
CREATE FUNCTION reserve_design_reference() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    IF TG_TABLE_NAME='commerce_order_expenses' THEN
        IF NEW.reverses IS NULL THEN
            INSERT INTO commerce_design_references VALUES(lower(NEW.source_reference));
        END IF;
    ELSIF NEW.previous IS NULL THEN
        INSERT INTO commerce_design_references VALUES(lower(NEW.reference));
    END IF;
    RETURN NEW;
END $$;
CREATE TRIGGER reserve_manual_design AFTER INSERT ON commerce_order_expenses
    FOR EACH ROW WHEN (NEW.kind='design') EXECUTE FUNCTION reserve_design_reference();
CREATE TRIGGER reserve_shared_design AFTER INSERT ON commerce_shared_expenses
    FOR EACH ROW WHEN (NEW.kind='design') EXECUTE FUNCTION reserve_design_reference();

CREATE VIEW commerce_current_shared_expenses AS
SELECT e.* FROM commerce_shared_expenses e
WHERE NOT EXISTS (SELECT 1 FROM commerce_shared_expenses newer WHERE newer.previous=e.id);

CREATE VIEW commerce_project_lines AS
SELECT l.id AS line_id,l.order_id,o.user_id,l.origin,l.unit_cents::numeric*l.quantity AS weight,
       coalesce(v.project_id,r.project_id) AS project_id
FROM commerce_order_lines l JOIN commerce_orders o ON o.id=l.order_id
LEFT JOIN studio_versions v ON v.id=l.studio_version_id
LEFT JOIN studio_quotes q ON q.id=o.studio_quote_id
LEFT JOIN studio_service_requests r ON r.id=q.request_id
WHERE l.studio_version_id IS NOT NULL OR l.origin='studio_design';

CREATE VIEW commerce_shared_allocations AS
SELECT e.id AS expense_id,l.order_id,e.kind,l.line_id,a.cents
FROM commerce_current_shared_expenses e
CROSS JOIN LATERAL jsonb_to_recordset(e.allocations) a(line_id uuid,cents bigint)
JOIN commerce_project_lines l ON l.line_id=a.line_id;

ALTER VIEW commerce_order_expense_allocations RENAME TO commerce_manual_expense_allocations;
CREATE VIEW commerce_order_expense_allocations AS
SELECT * FROM commerce_manual_expense_allocations
UNION ALL SELECT * FROM commerce_shared_allocations;

CREATE VIEW commerce_unresolved_project_costs AS
SELECT u.project_id,'ai'::text AS kind FROM studio_usage u
WHERE (u.status<>'released' OR u.provider_cost IS NOT NULL)
  AND NOT EXISTS (SELECT 1 FROM commerce_current_shared_expenses e WHERE e.usage_id=u.id)
UNION ALL
SELECT project_id,kind FROM commerce_current_shared_expenses WHERE allocations='[]' AND kind='design';

-- Count the original provider activity only once. Design entries have no provider row.
ALTER VIEW commerce_financial_activity RENAME TO commerce_activity_before_shared;
CREATE VIEW commerce_financial_activity AS
SELECT * FROM commerce_activity_before_shared
UNION ALL
SELECT 'order_expense','design',e.id::text,e.recorded_at,p.user_id,NULL::uuid,e.currency,
       e.original_amount::numeric*1000000,NULL::numeric,NULL::numeric,'design expense recorded'
FROM commerce_current_shared_expenses e JOIN studio_projects p ON p.id=e.project_id WHERE e.kind='design';
