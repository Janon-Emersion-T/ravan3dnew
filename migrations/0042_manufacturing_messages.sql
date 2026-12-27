INSERT INTO permissions(name) VALUES ('manufacturing.messages.manage');
INSERT INTO role_permissions SELECT r.id,p.id FROM roles r CROSS JOIN permissions p
WHERE r.name='Super Admin' AND p.name='manufacturing.messages.manage';

CREATE TABLE manufacturing_assignment_messages (
    id uuid PRIMARY KEY,
    sequence bigint GENERATED ALWAYS AS IDENTITY UNIQUE,
    assignment_id uuid NOT NULL REFERENCES manufacturing_assignments(id),
    actor uuid NOT NULL REFERENCES users(id),
    side text NOT NULL CHECK (side IN ('staff','partner')),
    body text NOT NULL CHECK (length(body) BETWEEN 1 AND 2000),
    created_at timestamptz NOT NULL DEFAULT clock_timestamp()
);
CREATE INDEX manufacturing_assignment_messages_timeline ON manufacturing_assignment_messages(assignment_id,sequence DESC);

CREATE TABLE manufacturing_message_reads (
    assignment_id uuid NOT NULL REFERENCES manufacturing_assignments(id),
    user_id uuid NOT NULL REFERENCES users(id),
    through bigint NOT NULL CHECK (through>0),
    PRIMARY KEY(assignment_id,user_id)
);
