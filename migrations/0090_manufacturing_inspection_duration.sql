ALTER TABLE manufacturing_inspections
    ADD COLUMN production_seconds integer CHECK (production_seconds BETWEEN 1 AND 31536000);
