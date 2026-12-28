ALTER TABLE manufacturing_partner_offers
    ADD COLUMN additional_colors text[] NOT NULL DEFAULT '{}',
    ADD COLUMN max_colors integer NOT NULL DEFAULT 1 CHECK (max_colors BETWEEN 1 AND 8),
    ADD COLUMN tolerance_microns integer CHECK (tolerance_microns BETWEEN 1 AND 100000),
    ADD COLUMN minimum_feature_microns integer CHECK (minimum_feature_microns BETWEEN 1 AND 100000),
    ADD CHECK (cardinality(additional_colors) <= 7 AND max_colors <= cardinality(additional_colors)+1
               AND (cardinality(additional_colors)=0 OR btrim(color)<>''));

CREATE FUNCTION manufacturing_palette_matches(primary_color text, extra_colors text[], color_limit integer, requested text[])
RETURNS boolean LANGUAGE sql IMMUTABLE STRICT AS $$
    SELECT cardinality(requested)<=color_limit AND NOT EXISTS(
        SELECT 1 FROM unnest(requested) AS colors(label)
        WHERE NOT EXISTS (SELECT 1 FROM unnest(array_prepend(primary_color,extra_colors)) AS available(label)
                          WHERE lower(available.label)=lower(colors.label))
    );
$$;
