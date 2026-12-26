CREATE DOMAIN ca_province AS text CHECK (VALUE IN ('AB','BC','MB','NB','NL','NS','NT','NU','ON','PE','QC','SK','YT'));

CREATE TABLE customer_addresses (
    id uuid PRIMARY KEY,
    user_id uuid NOT NULL REFERENCES users(id),
    label text NOT NULL,
    recipient text NOT NULL,
    line1 text NOT NULL,
    line2 text NOT NULL DEFAULT '',
    city text NOT NULL,
    province ca_province NOT NULL,
    postal_code text NOT NULL CHECK (postal_code ~ '^[A-Z][0-9][A-Z] [0-9][A-Z][0-9]$'),
    notes text NOT NULL DEFAULT '',
    is_default boolean NOT NULL DEFAULT false
);
CREATE INDEX customer_addresses_owner ON customer_addresses(user_id);
CREATE UNIQUE INDEX customer_addresses_default ON customer_addresses(user_id) WHERE is_default;

CREATE TABLE delivery_policy (
    singleton boolean PRIMARY KEY DEFAULT true CHECK (singleton),
    enabled boolean NOT NULL DEFAULT false,
    revision bigint NOT NULL DEFAULT 1,
    transfer_instructions text NOT NULL DEFAULT '',
    hold_hours integer NOT NULL DEFAULT 48 CHECK (hold_hours BETWEEN 2 AND 168)
);
INSERT INTO delivery_policy DEFAULT VALUES;

CREATE TABLE delivery_zones (
    id uuid PRIMARY KEY,
    province ca_province NOT NULL,
    postal_prefix text NOT NULL DEFAULT '' CHECK (postal_prefix='' OR postal_prefix ~ '^[A-Z][0-9][A-Z]$'),
    enabled boolean NOT NULL DEFAULT false,
    name text NOT NULL,
    carrier text NOT NULL,
    base_cents bigint NOT NULL CHECK (base_cents BETWEEN 0 AND 1000000),
    per_kg_cents bigint NOT NULL CHECK (per_kg_cents BETWEEN 0 AND 1000000),
    free_from_cents bigint CHECK (free_from_cents >= 0),
    tare_g integer NOT NULL CHECK (tare_g BETWEEN 0 AND 50000),
    max_gross_g integer NOT NULL CHECK (max_gross_g BETWEEN 1 AND 50000 AND max_gross_g > tare_g),
    length_mm integer NOT NULL CHECK (length_mm BETWEEN 1 AND 2000),
    width_mm integer NOT NULL CHECK (width_mm BETWEEN 1 AND 2000),
    height_mm integer NOT NULL CHECK (height_mm BETWEEN 1 AND 2000),
    padding_mm integer NOT NULL CHECK (padding_mm BETWEEN 0 AND 100 AND padding_mm * 2 < least(length_mm,width_mm,height_mm)),
    dim_divisor integer NOT NULL CHECK (dim_divisor BETWEEN 0 AND 100000),
    UNIQUE (province,postal_prefix)
);

CREATE TABLE delivery_tax_rules (
    province ca_province PRIMARY KEY,
    gst_bps integer NOT NULL CHECK (gst_bps BETWEEN 0 AND 3000),
    hst_bps integer NOT NULL CHECK (hst_bps BETWEEN 0 AND 3000),
    pst_bps integer NOT NULL CHECK (pst_bps BETWEEN 0 AND 3000),
    qst_bps integer NOT NULL CHECK (qst_bps BETWEEN 0 AND 3000),
    gst_shipping boolean NOT NULL,
    hst_shipping boolean NOT NULL,
    pst_shipping boolean NOT NULL,
    qst_shipping boolean NOT NULL,
    CHECK (hst_bps = 0 OR (gst_bps = 0 AND pst_bps = 0 AND qst_bps = 0))
);

ALTER TABLE commerce_orders ADD COLUMN shipping_cents bigint NOT NULL DEFAULT 0 CHECK (shipping_cents >= 0),
    ADD COLUMN delivery_snapshot jsonb;
ALTER TABLE commerce_orders DROP CONSTRAINT commerce_orders_check,
    DROP CONSTRAINT commerce_orders_delivery_method_check,
    DROP CONSTRAINT commerce_orders_payment_method_check;
ALTER TABLE commerce_orders ADD CHECK (total_cents = subtotal_cents + tax_cents + shipping_cents),
    ADD CHECK ((delivery_method='collection' AND delivery_snapshot IS NULL AND shipping_cents=0 AND payment_method IN ('cash_on_collection','stripe'))
        OR (delivery_method='shipping' AND jsonb_typeof(delivery_snapshot)='object' AND delivery_snapshot IS NOT NULL AND payment_method IN ('bank_transfer','stripe')));

ALTER TABLE commerce_payables ADD COLUMN shipping_cents bigint NOT NULL DEFAULT 0 CHECK (shipping_cents >= 0);
ALTER TABLE commerce_payables DROP CONSTRAINT commerce_payables_check,
    ADD CHECK (total_cents = subtotal_cents + tax_cents + shipping_cents - discount_cents AND total_cents >= 50);

ALTER TABLE commerce_refunds DROP CONSTRAINT commerce_refunds_method_check,
    ADD CHECK (method IN ('cash_on_collection','bank_transfer','stripe'));

CREATE TABLE commerce_shipments (
    order_id uuid PRIMARY KEY REFERENCES commerce_orders(id),
    carrier text NOT NULL,
    tracking_number text NOT NULL,
    tracking_url text,
    status text NOT NULL CHECK (status IN ('dispatched','delivered')),
    dispatched_at timestamptz NOT NULL DEFAULT now(),
    delivered_at timestamptz,
    CHECK ((status='delivered') = (delivered_at IS NOT NULL))
);
