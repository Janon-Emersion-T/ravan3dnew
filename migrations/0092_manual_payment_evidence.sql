CREATE TABLE commerce_payment_evidence (
    id uuid PRIMARY KEY,
    order_id uuid NOT NULL REFERENCES commerce_orders(id),
    reference text NOT NULL CHECK (length(reference) BETWEEN 1 AND 120),
    photograph bytea CHECK (octet_length(photograph) BETWEEN 1 AND 2097152),
    submitted_at timestamptz NOT NULL DEFAULT now(),
    UNIQUE (order_id,reference)
);
