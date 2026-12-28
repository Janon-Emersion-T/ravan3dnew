ALTER TABLE commerce_orders ADD UNIQUE (id, user_id);

CREATE TABLE commerce_quote_purchases (
    id uuid PRIMARY KEY DEFAULT gen_random_uuid(),
    order_id uuid NOT NULL,
    user_id uuid NOT NULL,
    catalog_request_id uuid,
    studio_quote_id uuid UNIQUE REFERENCES studio_quotes(id),
    line_origin text GENERATED ALWAYS AS (
        CASE WHEN catalog_request_id IS NOT NULL THEN 'catalog_customized' ELSE 'studio_model' END
    ) STORED,
    CHECK (num_nonnulls(catalog_request_id, studio_quote_id) = 1),
    FOREIGN KEY (order_id, user_id) REFERENCES commerce_orders(id, user_id),
    FOREIGN KEY (user_id, catalog_request_id) REFERENCES catalog_customization_requests(user_id, id),
    UNIQUE (user_id, catalog_request_id),
    UNIQUE (order_id, id, line_origin)
);

INSERT INTO commerce_quote_purchases(order_id, user_id, catalog_request_id, studio_quote_id)
SELECT id, user_id, catalog_request_id, studio_quote_id FROM commerce_orders
WHERE catalog_request_id IS NOT NULL OR (studio_quote_id IS NOT NULL AND design_stage IS NULL);

ALTER TABLE commerce_order_lines ADD COLUMN quote_purchase_id uuid;

UPDATE commerce_order_lines line SET quote_purchase_id = purchase.id
FROM commerce_quote_purchases purchase
WHERE purchase.order_id = line.order_id AND purchase.line_origin = line.origin;

ALTER TABLE commerce_order_lines
    ADD CHECK ((origin IN ('catalog_customized', 'studio_model')) = (quote_purchase_id IS NOT NULL)),
    ADD FOREIGN KEY (order_id, quote_purchase_id, origin)
        REFERENCES commerce_quote_purchases(order_id, id, line_origin);
