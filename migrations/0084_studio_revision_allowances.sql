CREATE TABLE studio_customer_revision_policies (
    user_id uuid PRIMARY KEY REFERENCES users(id),
    included_revisions integer NOT NULL CHECK (included_revisions BETWEEN 0 AND 99)
);

ALTER TABLE studio_service_requests
    ADD COLUMN included_revisions integer CHECK (included_revisions BETWEEN 0 AND 99),
    ADD COLUMN revision_unit_cents bigint CHECK (revision_unit_cents BETWEEN 0 AND 100000000);
UPDATE studio_service_requests r SET included_revisions=p.included_revisions,revision_unit_cents=p.revision_cents
FROM studio_professional_policy p WHERE r.kind='professional';

ALTER TABLE studio_quotes ADD COLUMN extra_revision_units integer CHECK (extra_revision_units BETWEEN 1 AND 49);

CREATE TABLE studio_revision_allowance_adjustments (
    id uuid PRIMARY KEY,
    request_id uuid NOT NULL REFERENCES studio_service_requests(id),
    actor uuid NOT NULL REFERENCES users(id),
    units integer NOT NULL CHECK (units BETWEEN -49 AND 49 AND units<>0),
    reason text NOT NULL CHECK (char_length(reason) BETWEEN 1 AND 1200),
    created_at timestamptz NOT NULL DEFAULT now()
);
CREATE INDEX studio_revision_allowance_request ON studio_revision_allowance_adjustments(request_id);

CREATE VIEW studio_revision_balances AS
SELECT r.id,
       coalesce(r.included_revisions,0) AS included,
       r.revision_unit_cents,
       greatest((SELECT count(*) FROM studio_design_revisions d WHERE d.request_id=r.id)-1,0) AS used,
       coalesce((SELECT sum(a.units) FROM studio_revision_allowance_adjustments a WHERE a.request_id=r.id),0) AS adjustments,
       coalesce((SELECT sum(
         CASE WHEN EXISTS (
                SELECT 1 FROM commerce_orders o WHERE o.studio_quote_id=q.id AND o.design_stage IN ('full','balance') AND o.status='paid'
                AND NOT EXISTS (SELECT 1 FROM commerce_refunds f WHERE f.order_id=o.id AND f.status NOT IN ('failed','canceled'))
              ) THEN coalesce(q.extra_revision_units,(q.snapshot->'fees'->>'revisions')::integer,0) ELSE 0 END)
         FROM studio_quotes q JOIN studio_quote_decisions d ON d.quote_id=q.id AND d.decision='accepted'
         WHERE q.request_id=r.id),0) AS purchased
FROM studio_service_requests r WHERE r.kind='professional';
