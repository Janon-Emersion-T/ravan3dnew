ALTER TABLE commerce_document_identity ADD COLUMN quotation_prefix text NOT NULL DEFAULT 'QUO'
    CHECK (quotation_prefix ~ '^[A-Z0-9]{1,12}$');
INSERT INTO commerce_document_numbering(kind) VALUES ('quotation');

ALTER TABLE commerce_documents
    ALTER COLUMN order_id DROP NOT NULL,
    ADD COLUMN quote_id uuid REFERENCES studio_quotes(id),
    DROP CONSTRAINT commerce_documents_order_id_refund_id_kind_key,
    ADD CONSTRAINT commerce_document_source CHECK (
        (kind = 'quotation' AND quote_id IS NOT NULL AND order_id IS NULL) OR
        (kind <> 'quotation' AND quote_id IS NULL AND order_id IS NOT NULL)
    );
CREATE UNIQUE INDEX commerce_order_document_kind ON commerce_documents(order_id,refund_id,kind)
    NULLS NOT DISTINCT WHERE order_id IS NOT NULL;
CREATE UNIQUE INDEX commerce_quote_document ON commerce_documents(quote_id) WHERE quote_id IS NOT NULL;
