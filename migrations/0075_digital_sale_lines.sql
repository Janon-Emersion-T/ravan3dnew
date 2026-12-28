ALTER TABLE studio_digital_sales ADD COLUMN order_line_id uuid;

UPDATE studio_digital_sales sale SET order_line_id = line.id
FROM commerce_order_lines line
WHERE line.order_id = sale.order_id AND line.origin = 'studio_digital';

ALTER TABLE studio_digital_sales
    ALTER COLUMN order_line_id SET NOT NULL,
    DROP CONSTRAINT studio_digital_sales_pkey,
    ADD PRIMARY KEY (order_line_id),
    ADD FOREIGN KEY (order_id, order_line_id) REFERENCES commerce_order_lines(order_id, id);

CREATE INDEX studio_digital_sales_order ON studio_digital_sales(order_id);
