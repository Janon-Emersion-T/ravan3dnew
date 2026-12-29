CREATE TABLE delivery_tax_registrations (
    province ca_province NOT NULL,
    component text NOT NULL CHECK (component IN ('GST','HST','PST','QST')),
    registration_reference text NOT NULL CHECK (length(registration_reference) BETWEEN 1 AND 120),
    starts_on date NOT NULL,
    expires_on date CHECK (expires_on >= starts_on),
    enabled boolean NOT NULL DEFAULT true,
    PRIMARY KEY (province, component)
);

CREATE TABLE delivery_tax_exemptions (
    id uuid NOT NULL UNIQUE,
    user_id uuid NOT NULL REFERENCES users(id),
    province ca_province NOT NULL,
    component text NOT NULL CHECK (component IN ('GST','HST','PST','QST')),
    evidence_reference text NOT NULL CHECK (length(evidence_reference) BETWEEN 1 AND 120),
    starts_on date NOT NULL,
    expires_on date NOT NULL CHECK (expires_on >= starts_on),
    enabled boolean NOT NULL DEFAULT true,
    PRIMARY KEY (user_id, province, component)
);
