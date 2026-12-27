INSERT INTO permissions(name) VALUES ('manufacturing.quotes.manage');
INSERT INTO role_permissions SELECT r.id,p.id FROM roles r CROSS JOIN permissions p
WHERE r.name='Super Admin' AND p.name='manufacturing.quotes.manage';

CREATE TABLE manufacturing_quote_requests (
    id uuid PRIMARY KEY,
    service_id uuid NOT NULL REFERENCES studio_service_requests(id),
    version_id uuid NOT NULL REFERENCES studio_versions(id),
    specification jsonb NOT NULL,
    share_model boolean NOT NULL,
    expires_at timestamptz NOT NULL,
    state text NOT NULL DEFAULT 'open' CHECK (state IN ('open','approved','cancelled')),
    actor uuid NOT NULL REFERENCES users(id),
    created_at timestamptz NOT NULL DEFAULT now()
);
CREATE INDEX manufacturing_quote_requests_service ON manufacturing_quote_requests(service_id,created_at DESC);

CREATE TABLE manufacturing_quote_invitations (
    id uuid PRIMARY KEY DEFAULT gen_random_uuid(),
    request_id uuid NOT NULL REFERENCES manufacturing_quote_requests(id),
    partner_id uuid NOT NULL REFERENCES manufacturing_partners(id),
    offer_id uuid NOT NULL REFERENCES manufacturing_partner_offers(id),
    capability_snapshot jsonb NOT NULL,
    declined_at timestamptz,
    UNIQUE(request_id,partner_id),
    UNIQUE(request_id,id)
);
CREATE INDEX manufacturing_quote_invitations_partner ON manufacturing_quote_invitations(partner_id,request_id);

CREATE TABLE manufacturing_quote_responses (
    id uuid PRIMARY KEY,
    invitation_id uuid NOT NULL REFERENCES manufacturing_quote_invitations(id),
    revision integer NOT NULL CHECK (revision>0),
    terms jsonb NOT NULL,
    total_cents bigint NOT NULL CHECK (total_cents BETWEEN 0 AND 100000000),
    expires_at timestamptz NOT NULL,
    submitted_by uuid NOT NULL REFERENCES users(id),
    submitted_at timestamptz NOT NULL DEFAULT now(),
    rejected_at timestamptz,
    UNIQUE(invitation_id,revision),
    UNIQUE(invitation_id,id)
);

CREATE TABLE manufacturing_quote_messages (
    id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    invitation_id uuid NOT NULL REFERENCES manufacturing_quote_invitations(id),
    actor uuid NOT NULL REFERENCES users(id),
    side text NOT NULL CHECK (side IN ('staff','partner')),
    body text NOT NULL,
    created_at timestamptz NOT NULL DEFAULT now()
);
CREATE INDEX manufacturing_quote_messages_invitation ON manufacturing_quote_messages(invitation_id,id);

CREATE TABLE manufacturing_approved_quotes (
    request_id uuid PRIMARY KEY,
    invitation_id uuid NOT NULL,
    response_id uuid NOT NULL UNIQUE,
    actor uuid NOT NULL REFERENCES users(id),
    total_cents bigint NOT NULL CHECK (total_cents BETWEEN 0 AND 100000000),
    snapshot jsonb NOT NULL,
    approved_at timestamptz NOT NULL DEFAULT now(),
    FOREIGN KEY(request_id,invitation_id) REFERENCES manufacturing_quote_invitations(request_id,id),
    FOREIGN KEY(invitation_id,response_id) REFERENCES manufacturing_quote_responses(invitation_id,id)
);
