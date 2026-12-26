use super::*;
use std::collections::BTreeMap;

const TEXT: &[&str] = &[
    "product_name",
    "category",
    "purpose",
    "functional_requirements",
    "material",
    "primary_color",
    "additional_colors",
    "surface_finish",
    "strength",
    "flexibility",
    "load_requirements",
    "infill",
    "layer_quality",
    "engraving",
    "embossing",
    "personalized_text",
    "logo_reference",
    "instructions",
];
const NUMBERS: &[&str] = &[
    "height_mm",
    "width_mm",
    "depth_mm",
    "length_mm",
    "diameter_mm",
    "thickness_mm",
    "target_weight_g",
    "quantity",
    "budget_cents",
];

pub(super) fn validate(value: Value) -> Result<Value> {
    let object = value.as_object().ok_or_else(bad)?;
    let mut normalized = serde_json::Map::new();
    for (key, value) in object {
        if !TEXT.contains(&key.as_str()) && !NUMBERS.contains(&key.as_str()) {
            return Err(bad());
        }
        if value.is_null() {
            continue;
        }
        if TEXT.contains(&key.as_str()) {
            let max = if matches!(key.as_str(), "instructions" | "functional_requirements") {
                1200
            } else {
                180
            };
            let text = clean(value.as_str().ok_or_else(bad)?, max, true)?;
            if !text.is_empty() {
                normalized.insert(key.clone(), json!(text));
            }
        } else {
            let number = value.as_i64().ok_or_else(bad)?;
            let max = match key.as_str() {
                "quantity" => 99,
                "budget_cents" => 100_000_000,
                "target_weight_g" => 1_000_000,
                _ => 100_000,
            };
            if !(1..=max).contains(&number) {
                return Err(bad());
            }
            normalized.insert(key.clone(), json!(number));
        }
    }
    Ok(Value::Object(normalized))
}

pub(super) fn schema() -> Value {
    let mut fields = BTreeMap::new();
    for name in TEXT {
        fields.insert(*name, json!({"type":["string","null"]}));
    }
    for name in NUMBERS {
        fields.insert(*name, json!({"type":["integer","null"]}));
    }
    json!({"type":"object","properties":fields,"required": fields.keys().collect::<Vec<_>>(),
           "additionalProperties":false})
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn accepts_only_normalized_design_fields() {
        assert!(validate(json!({"height_mm":152,"material":" PLA "})).is_ok());
        assert!(validate(json!({"height_mm":"6 in"})).is_err());
        assert!(validate(json!({"credit_balance":500})).is_err());
        assert!(validate(json!({"quantity":100})).is_err());
    }
}
