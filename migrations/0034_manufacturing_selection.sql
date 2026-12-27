INSERT INTO permissions(name) VALUES ('manufacturing.selection.manage'),('manufacturing.selection.override');
INSERT INTO role_permissions SELECT r.id,p.id FROM roles r CROSS JOIN permissions p
WHERE r.name='Super Admin' AND p.name IN ('manufacturing.selection.manage','manufacturing.selection.override');

CREATE TABLE manufacturing_selection_policy (
    singleton boolean PRIMARY KEY DEFAULT true CHECK (singleton),
    revision bigint NOT NULL DEFAULT 1,
    mode text NOT NULL CHECK (mode IN ('manual','hybrid','automatic')),
    manufacturing_weight integer NOT NULL CHECK (manufacturing_weight BETWEEN 0 AND 100),
    shipping_weight integer NOT NULL CHECK (shipping_weight BETWEEN 0 AND 100),
    time_weight integer NOT NULL CHECK (time_weight BETWEEN 0 AND 100),
    quality_weight integer NOT NULL CHECK (quality_weight BETWEEN 0 AND 100),
    reliability_weight integer NOT NULL CHECK (reliability_weight BETWEEN 0 AND 100),
    priority_weight integer NOT NULL CHECK (priority_weight BETWEEN 0 AND 100),
    CHECK (manufacturing_weight+shipping_weight+time_weight+quality_weight+reliability_weight+priority_weight>0)
);
INSERT INTO manufacturing_selection_policy(mode,manufacturing_weight,shipping_weight,time_weight,quality_weight,
    reliability_weight,priority_weight) VALUES ('manual',35,15,15,15,15,5);

CREATE TABLE manufacturing_selection_recommendations (
    id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    request_id uuid NOT NULL REFERENCES manufacturing_quote_requests(id),
    response_id uuid REFERENCES manufacturing_quote_responses(id),
    actor uuid NOT NULL REFERENCES users(id),
    snapshot jsonb NOT NULL,
    created_at timestamptz NOT NULL DEFAULT now()
);
CREATE INDEX manufacturing_selection_request ON manufacturing_selection_recommendations(request_id,id DESC);
