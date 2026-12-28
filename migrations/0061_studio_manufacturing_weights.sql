ALTER TABLE studio_reviews ADD COLUMN approved_weight_g integer;
ALTER TABLE studio_reviews ADD CHECK
    (approved_weight_g IS NULL OR (approved_weight_g BETWEEN 1 AND 1000000 AND decision='approved'));

ALTER TABLE manufacturing_inspections ADD COLUMN sample_quantity integer
    CHECK (sample_quantity IS NULL OR (sample_quantity BETWEEN 1 AND 10000 AND weight_g IS NOT NULL));
