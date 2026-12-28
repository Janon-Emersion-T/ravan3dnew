CREATE TABLE cart_saved_offers (
    user_id uuid NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    kind text NOT NULL CHECK (kind IN ('customization','manufacturing','public_digital','private_digital')),
    source_id uuid NOT NULL,
    added_at timestamptz NOT NULL DEFAULT now(),
    PRIMARY KEY (user_id, kind, source_id)
);
