INSERT INTO permissions(name) VALUES ('inventory.adjust');
INSERT INTO role_permissions(role_id,permission_id)
SELECT r.id,p.id FROM roles r CROSS JOIN permissions p
WHERE r.name IN ('Super Admin','Administrator','Inventory') AND p.name='inventory.adjust';

CREATE TABLE finished_stock_exceptions (
    id uuid PRIMARY KEY,
    product_id uuid NOT NULL REFERENCES catalog_products(id),
    variant_id uuid REFERENCES catalog_product_variants(id),
    order_line_id uuid REFERENCES commerce_order_lines(id),
    actor uuid NOT NULL REFERENCES users(id),
    kind text NOT NULL CHECK (kind IN ('adjustment','damage','return_restock','return_damaged')),
    quantity integer NOT NULL CHECK (quantity<>0),
    before_stock integer NOT NULL CHECK (before_stock>=0),
    after_stock integer NOT NULL CHECK (after_stock>=0),
    reason text NOT NULL CHECK (length(reason) BETWEEN 1 AND 500),
    recorded_at timestamptz NOT NULL DEFAULT now(),
    CHECK ((order_line_id IS NOT NULL)=(kind IN ('return_restock','return_damaged'))),
    CHECK (kind NOT IN ('return_restock','return_damaged') OR quantity>0),
    CHECK (kind<>'damage' OR quantity<0),
    CHECK (after_stock::bigint=before_stock::bigint+CASE WHEN kind='return_damaged' THEN 0 ELSE quantity END)
);
CREATE INDEX finished_stock_exceptions_product ON finished_stock_exceptions(product_id,recorded_at DESC,id);
CREATE INDEX finished_stock_exceptions_line ON finished_stock_exceptions(order_line_id) WHERE order_line_id IS NOT NULL;

CREATE FUNCTION deny_finished_stock_exception_edit() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    RAISE EXCEPTION 'Finished stock exception history is append-only';
END
$$;
CREATE TRIGGER finished_stock_exception_immutable BEFORE UPDATE OR DELETE ON finished_stock_exceptions
FOR EACH ROW EXECUTE FUNCTION deny_finished_stock_exception_edit();
