ALTER TABLE commerce_document_identity
    ADD COLUMN purchase_order_prefix text NOT NULL DEFAULT 'PO' CHECK (purchase_order_prefix ~ '^[A-Z0-9]{1,12}$'),
    ADD COLUMN partner_statement_prefix text NOT NULL DEFAULT 'STM' CHECK (partner_statement_prefix ~ '^[A-Z0-9]{1,12}$');
INSERT INTO commerce_document_numbering(kind) VALUES ('purchase_order'),('partner_statement');

ALTER TABLE commerce_documents
    ADD COLUMN partner_id uuid REFERENCES manufacturing_partners(id),
    ADD COLUMN assignment_id uuid REFERENCES manufacturing_assignments(id),
    ADD COLUMN period_start date,
    ADD COLUMN period_end date,
    DROP CONSTRAINT commerce_document_source,
    ADD CONSTRAINT commerce_document_source CHECK (
        (kind = 'quotation' AND quote_id IS NOT NULL AND order_id IS NULL AND partner_id IS NULL) OR
        (kind IN ('invoice','receipt','refund_confirmation','credit_note') AND quote_id IS NULL AND order_id IS NOT NULL AND partner_id IS NULL) OR
        (kind IN ('purchase_order','partner_statement') AND quote_id IS NULL AND order_id IS NULL AND partner_id IS NOT NULL)
    ),
    ADD CHECK ((kind = 'purchase_order') = (assignment_id IS NOT NULL)),
    ADD CHECK ((kind = 'partner_statement' AND period_start IS NOT NULL AND period_end >= period_start AND period_end IS NOT NULL)
            OR (kind <> 'partner_statement' AND period_start IS NULL AND period_end IS NULL));

CREATE UNIQUE INDEX commerce_purchase_order_document ON commerce_documents(assignment_id) WHERE assignment_id IS NOT NULL;
CREATE UNIQUE INDEX commerce_partner_statement_period ON commerce_documents(partner_id,period_start,period_end) WHERE kind='partner_statement';
CREATE INDEX manufacturing_invoice_decisions_for_statements ON auth_audit_logs ((details->>'invoice'), created_at)
    WHERE event='manufacturing.invoice.decision';
