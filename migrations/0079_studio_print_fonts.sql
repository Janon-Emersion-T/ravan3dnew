CREATE TABLE studio_print_fonts (
    id uuid PRIMARY KEY,
    label text NOT NULL CHECK (char_length(label) BETWEEN 1 AND 100),
    license text NOT NULL CHECK (char_length(license) BETWEEN 1 AND 1000),
    contents bytea NOT NULL CHECK (octet_length(contents) BETWEEN 1 AND 2097152),
    enabled boolean NOT NULL DEFAULT false,
    uploaded_by uuid NOT NULL REFERENCES users(id),
    created_at timestamptz NOT NULL DEFAULT now()
);
