CREATE TABLE finished_stock_locations (
    id uuid PRIMARY KEY,
    name text NOT NULL CHECK (length(name) BETWEEN 1 AND 100)
);

CREATE UNIQUE INDEX finished_stock_location_name ON finished_stock_locations(lower(name));

CREATE TABLE finished_stock_location_balances (
    location_id uuid NOT NULL REFERENCES finished_stock_locations(id),
    product_id uuid NOT NULL REFERENCES catalog_products(id) ON DELETE CASCADE,
    variant_id uuid REFERENCES catalog_product_variants(id) ON DELETE CASCADE,
    quantity integer NOT NULL CHECK (quantity>=0),
    UNIQUE NULLS NOT DISTINCT (location_id,product_id,variant_id)
);

CREATE INDEX finished_stock_location_sku ON finished_stock_location_balances(product_id,variant_id);

CREATE TABLE finished_stock_location_reservations (
    order_line_id uuid NOT NULL REFERENCES commerce_order_lines(id),
    location_id uuid NOT NULL REFERENCES finished_stock_locations(id),
    quantity integer NOT NULL CHECK (quantity>0),
    PRIMARY KEY(order_line_id,location_id)
);

CREATE FUNCTION guard_located_finished_stock() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    IF TG_TABLE_NAME='catalog_products' THEN
        IF NEW.stock < (SELECT coalesce(sum(quantity),0) FROM finished_stock_location_balances
                        WHERE product_id=NEW.id AND variant_id IS NULL) THEN
            RAISE EXCEPTION 'Stock cannot be less than stock assigned to named locations'
                USING ERRCODE='23514';
        END IF;
    ELSE
        IF NEW.stock < (SELECT coalesce(sum(quantity),0) FROM finished_stock_location_balances
                        WHERE product_id=NEW.product_id AND variant_id=NEW.id) THEN
            RAISE EXCEPTION 'Stock cannot be less than stock assigned to named locations'
                USING ERRCODE='23514';
        END IF;
    END IF;
    RETURN NEW;
END
$$;

CREATE TRIGGER preserve_located_product_stock BEFORE UPDATE OF stock ON catalog_products
FOR EACH ROW EXECUTE FUNCTION guard_located_finished_stock();
CREATE TRIGGER preserve_located_variant_stock BEFORE UPDATE OF stock ON catalog_product_variants
FOR EACH ROW EXECUTE FUNCTION guard_located_finished_stock();

CREATE FUNCTION reserve_finished_stock_at_locations(line_uuid uuid) RETURNS void LANGUAGE plpgsql AS $$
DECLARE
    line commerce_order_lines%ROWTYPE;
    location_balance record;
    remaining integer;
    reserved integer;
BEGIN
    SELECT * INTO STRICT line FROM commerce_order_lines WHERE id=line_uuid;
    remaining := line.quantity;
    FOR location_balance IN
        SELECT location_id,quantity FROM finished_stock_location_balances
        WHERE product_id=line.product_id AND variant_id IS NOT DISTINCT FROM line.variant_id AND quantity>0
        ORDER BY location_id FOR UPDATE
    LOOP
        reserved := least(location_balance.quantity,remaining);
        UPDATE finished_stock_location_balances SET quantity=quantity-reserved
        WHERE location_id=location_balance.location_id AND product_id=line.product_id
          AND variant_id IS NOT DISTINCT FROM line.variant_id;
        INSERT INTO finished_stock_location_reservations VALUES(line_uuid,location_balance.location_id,reserved);
        remaining := remaining-reserved;
        EXIT WHEN remaining=0;
    END LOOP;
END
$$;
