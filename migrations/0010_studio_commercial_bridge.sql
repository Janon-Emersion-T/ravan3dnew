ALTER TABLE commerce_orders ADD COLUMN studio_quote_id uuid UNIQUE REFERENCES studio_quotes(id);
ALTER TABLE commerce_order_lines ALTER COLUMN product_id DROP NOT NULL;
ALTER TABLE commerce_order_lines ADD COLUMN studio_version_id uuid REFERENCES studio_versions(id);
ALTER TABLE commerce_order_lines DROP CONSTRAINT commerce_order_lines_origin_check;
ALTER TABLE commerce_order_lines ADD CONSTRAINT commerce_order_lines_origin_check CHECK (
    (origin IN ('catalog_product','catalog_variant') AND product_id IS NOT NULL AND studio_version_id IS NULL)
    OR (origin='studio_model' AND product_id IS NULL AND variant_id IS NULL AND studio_version_id IS NOT NULL AND NOT stock_reserved)
);

CREATE TABLE studio_materials (
    name text PRIMARY KEY,
    enabled boolean NOT NULL DEFAULT true,
    density_mg_per_cm3 integer NOT NULL CHECK (density_mg_per_cm3 BETWEEN 1 AND 50000),
    cents_per_kg bigint NOT NULL CHECK (cents_per_kg BETWEEN 0 AND 10000000),
    speed_mm3_per_minute integer NOT NULL CHECK (speed_mm3_per_minute BETWEEN 1 AND 1000000),
    printer_cents_hour bigint NOT NULL CHECK (printer_cents_hour BETWEEN 0 AND 10000000),
    labor_cents bigint NOT NULL CHECK (labor_cents BETWEEN 0 AND 10000000),
    setup_cents bigint NOT NULL CHECK (setup_cents BETWEEN 0 AND 10000000),
    shell_microns integer NOT NULL CHECK (shell_microns BETWEEN 100 AND 20000),
    infill_percent integer NOT NULL CHECK (infill_percent BETWEEN 1 AND 100),
    support_percent integer NOT NULL CHECK (support_percent BETWEEN 0 AND 100),
    waste_percent integer NOT NULL CHECK (waste_percent BETWEEN 0 AND 100),
    margin_basis_points integer NOT NULL CHECK (margin_basis_points BETWEEN 0 AND 9000),
    minimum_cents bigint NOT NULL CHECK (minimum_cents BETWEEN 0 AND 10000000),
    printer_width_mm integer NOT NULL CHECK (printer_width_mm BETWEEN 1 AND 100000),
    printer_height_mm integer NOT NULL CHECK (printer_height_mm BETWEEN 1 AND 100000),
    printer_depth_mm integer NOT NULL CHECK (printer_depth_mm BETWEEN 1 AND 100000)
);
CREATE TABLE studio_professional_policy (
    singleton boolean PRIMARY KEY DEFAULT true CHECK (singleton),
    consultation_cents bigint NOT NULL DEFAULT 0 CHECK (consultation_cents BETWEEN 0 AND 100000000),
    hourly_cents bigint NOT NULL DEFAULT 0 CHECK (hourly_cents BETWEEN 0 AND 100000000),
    minimum_cents bigint NOT NULL DEFAULT 0 CHECK (minimum_cents BETWEEN 0 AND 100000000),
    fixed_cents bigint CHECK (fixed_cents BETWEEN 0 AND 100000000),
    included_revisions integer NOT NULL DEFAULT 1 CHECK (included_revisions BETWEEN 0 AND 99),
    revision_cents bigint NOT NULL DEFAULT 0 CHECK (revision_cents BETWEEN 0 AND 100000000),
    estimated_days integer NOT NULL DEFAULT 7 CHECK (estimated_days BETWEEN 1 AND 365)
);
INSERT INTO studio_professional_policy DEFAULT VALUES;

CREATE TABLE studio_digital_policies (
    version_id uuid PRIMARY KEY REFERENCES studio_versions(id),
    enabled boolean NOT NULL DEFAULT false,
    price_cents bigint NOT NULL CHECK (price_cents BETWEEN 0 AND 100000000),
    license text NOT NULL CHECK (license IN ('personal','commercial')),
    max_downloads integer NOT NULL CHECK (max_downloads BETWEEN 1 AND 100),
    entitlement_days integer NOT NULL CHECK (entitlement_days BETWEEN 1 AND 3650)
);
