INSERT INTO permissions(name) VALUES ('documents.configure');
INSERT INTO role_permissions SELECT r.id,p.id FROM roles r CROSS JOIN permissions p
WHERE r.name='Super Admin' AND p.name='documents.configure';

CREATE TABLE commerce_document_identity (
    singleton boolean PRIMARY KEY DEFAULT true CHECK (singleton),
    revision bigint NOT NULL DEFAULT 1,
    business_name text NOT NULL DEFAULT 'Ravan3D',
    address text NOT NULL DEFAULT '',
    registration text NOT NULL DEFAULT '',
    tax_number text NOT NULL DEFAULT '',
    accent text NOT NULL DEFAULT '#2a584c' CHECK (accent ~ '^#[0-9a-fA-F]{6}$'),
    invoice_prefix text NOT NULL DEFAULT 'INV' CHECK (invoice_prefix ~ '^[A-Z0-9]{1,12}$'),
    receipt_prefix text NOT NULL DEFAULT 'REC' CHECK (receipt_prefix ~ '^[A-Z0-9]{1,12}$'),
    refund_prefix text NOT NULL DEFAULT 'REF' CHECK (refund_prefix ~ '^[A-Z0-9]{1,12}$'),
    credit_prefix text NOT NULL DEFAULT 'CRN' CHECK (credit_prefix ~ '^[A-Z0-9]{1,12}$')
);
INSERT INTO commerce_document_identity DEFAULT VALUES;

CREATE TABLE commerce_document_numbering (
    kind text PRIMARY KEY,
    next_number bigint NOT NULL DEFAULT 1 CHECK (next_number>0)
);
INSERT INTO commerce_document_numbering(kind) VALUES ('invoice'),('receipt'),('refund_confirmation'),('credit_note');

CREATE TABLE commerce_documents (
    id uuid PRIMARY KEY,
    order_id uuid NOT NULL REFERENCES commerce_orders(id),
    refund_id uuid REFERENCES commerce_refunds(id),
    kind text NOT NULL REFERENCES commerce_document_numbering(kind),
    number text NOT NULL,
    created_at timestamptz NOT NULL,
    snapshot jsonb NOT NULL,
    contents bytea NOT NULL,
    CHECK ((refund_id IS NOT NULL)=(kind IN ('refund_confirmation','credit_note'))),
    UNIQUE (kind,number),
    UNIQUE NULLS NOT DISTINCT (order_id,refund_id,kind)
);

CREATE FUNCTION deny_commerce_document_edit() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    RAISE EXCEPTION 'Issued financial documents are immutable';
END
$$;
CREATE TRIGGER commerce_documents_immutable
    BEFORE UPDATE OR DELETE ON commerce_documents
    FOR EACH ROW EXECUTE FUNCTION deny_commerce_document_edit();
