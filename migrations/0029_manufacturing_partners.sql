INSERT INTO permissions(name) VALUES ('manufacturing.partners.manage');
INSERT INTO role_permissions SELECT r.id,p.id FROM roles r CROSS JOIN permissions p
WHERE r.name='Super Admin' AND p.name='manufacturing.partners.manage';

CREATE TABLE manufacturing_partners (
    id uuid PRIMARY KEY,
    company text NOT NULL CHECK (length(company) BETWEEN 1 AND 140),
    contact text NOT NULL,
    email text NOT NULL,
    phone text NOT NULL,
    enabled boolean NOT NULL,
    priority integer NOT NULL CHECK (priority BETWEEN 0 AND 10000),
    payment_terms_days integer NOT NULL CHECK (payment_terms_days BETWEEN 0 AND 365),
    quality_standard text NOT NULL,
    availability_note text NOT NULL,
    updated_at timestamptz NOT NULL DEFAULT now(),
    updated_by uuid NOT NULL REFERENCES users(id)
);

CREATE TABLE manufacturing_partner_locations (
    id uuid PRIMARY KEY,
    partner_id uuid NOT NULL REFERENCES manufacturing_partners(id),
    label text NOT NULL,
    address text NOT NULL,
    regions ca_province[] NOT NULL,
    enabled boolean NOT NULL,
    ships_to_ravan boolean NOT NULL,
    ships_direct boolean NOT NULL,
    allows_collection boolean NOT NULL,
    shipping_note text NOT NULL,
    UNIQUE(id,partner_id)
);

CREATE TABLE manufacturing_partner_offers (
    id uuid PRIMARY KEY,
    partner_id uuid NOT NULL REFERENCES manufacturing_partners(id),
    location_id uuid NOT NULL,
    technology text NOT NULL,
    material text NOT NULL,
    color text NOT NULL,
    finish text NOT NULL,
    width_mm integer NOT NULL CHECK (width_mm BETWEEN 1 AND 100000),
    depth_mm integer NOT NULL CHECK (depth_mm BETWEEN 1 AND 100000),
    height_mm integer NOT NULL CHECK (height_mm BETWEEN 1 AND 100000),
    unit_cents bigint NOT NULL CHECK (unit_cents BETWEEN 0 AND 1000000000),
    setup_cents bigint NOT NULL CHECK (setup_cents BETWEEN 0 AND 1000000000),
    shipping_cents bigint NOT NULL CHECK (shipping_cents BETWEEN 0 AND 1000000000),
    min_quantity integer NOT NULL CHECK (min_quantity BETWEEN 1 AND 10000),
    turnaround_days integer NOT NULL CHECK (turnaround_days BETWEEN 1 AND 365),
    restrictions text NOT NULL,
    enabled boolean NOT NULL,
    FOREIGN KEY(location_id,partner_id) REFERENCES manufacturing_partner_locations(id,partner_id)
);
CREATE INDEX manufacturing_offer_partner ON manufacturing_partner_offers(partner_id,location_id);

CREATE TABLE manufacturing_partner_performance (
    id uuid PRIMARY KEY,
    partner_id uuid NOT NULL REFERENCES manufacturing_partners(id),
    actor uuid NOT NULL REFERENCES users(id),
    category text NOT NULL CHECK (category IN ('quality','on_time','late','rework','reliability')),
    note text NOT NULL,
    created_at timestamptz NOT NULL DEFAULT now()
);
CREATE INDEX manufacturing_performance_recent ON manufacturing_partner_performance(partner_id,created_at DESC);
