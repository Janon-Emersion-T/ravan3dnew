CREATE TABLE commerce_refund_requests (
    id uuid PRIMARY KEY,
    order_id uuid NOT NULL REFERENCES commerce_orders(id),
    requested_cents bigint NOT NULL CHECK (requested_cents>0),
    reason text NOT NULL CHECK (length(reason) BETWEEN 1 AND 500),
    requested_at timestamptz NOT NULL DEFAULT now()
);
CREATE INDEX commerce_refund_requests_order ON commerce_refund_requests(order_id);
CREATE TABLE commerce_refund_request_decisions (
    request_id uuid PRIMARY KEY REFERENCES commerce_refund_requests(id),
    actor uuid NOT NULL REFERENCES users(id),
    approved_cents bigint CHECK (approved_cents>0),
    note text NOT NULL CHECK (length(note) BETWEEN 1 AND 500),
    decided_at timestamptz NOT NULL DEFAULT now()
);
ALTER TABLE commerce_refunds ADD COLUMN request_id uuid UNIQUE REFERENCES commerce_refund_requests(id);
