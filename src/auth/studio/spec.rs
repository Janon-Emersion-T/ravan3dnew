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

pub(super) fn designer_requirements(value: &Value) -> Value {
    let fields = TEXT
        .iter()
        .chain(NUMBERS)
        .copied()
        .filter(|key| *key != "budget_cents")
        .chain(["professional_instructions"]);
    Value::Object(
        fields
            .filter_map(|key| value.get(key).map(|v| (key.to_owned(), v.clone())))
            .collect(),
    )
}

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

pub(super) fn text_prompt(specification: &Value, instructions: &str) -> Result<String> {
    if instructions.is_empty()
        && [
            "product_name",
            "purpose",
            "functional_requirements",
            "instructions",
        ]
        .iter()
        .all(|key| specification[key].is_null())
    {
        return Err(bad());
    }

    let mut prompt = instructions.to_owned();
    for (key, label, unit) in [
        ("product_name", "Product", ""),
        ("purpose", "Intended use", ""),
        ("width_mm", "Width", " mm"),
        ("height_mm", "Height", " mm"),
        ("depth_mm", "Depth", " mm"),
        ("length_mm", "Length", " mm"),
        ("diameter_mm", "Diameter", " mm"),
        ("thickness_mm", "Thickness", " mm"),
        ("functional_requirements", "Functional requirements", ""),
        ("instructions", "Design requirements", ""),
        ("material", "Material", ""),
        ("primary_color", "Color", ""),
        ("surface_finish", "Finish", ""),
        ("personalized_text", "Personalized text", ""),
    ] {
        let value = &specification[key];
        if value.is_null() {
            continue;
        }
        if !prompt.is_empty() {
            prompt.push('\n');
        }
        prompt.push_str(label);
        prompt.push_str(": ");
        if let Some(text) = value.as_str() {
            prompt.push_str(text);
        } else {
            prompt.push_str(&value.to_string());
        }
        prompt.push_str(unit);
    }
    // The Tripo H-series endpoint accepts up to 1,024 characters.
    Ok(prompt.chars().take(1_024).collect())
}

pub(super) fn assistant_fields() -> Vec<&'static str> {
    TEXT.iter().chain(NUMBERS).copied().collect()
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
    fn saved_design_prompt_preserves_dimensions_and_unicode() {
        let s = json!({"product_name":"Phone stand","height_mm":150,"budget_cents":5000,
            "functional_requirements":"é".repeat(1200)});
        let prompt = text_prompt(&s, "Add a cable opening.").unwrap();
        assert!(prompt.starts_with("Add a cable opening.\nProduct: Phone stand"));
        assert!(prompt.contains("Height: 150 mm"));
        assert!(!prompt.contains("5000"));
        assert_eq!(prompt.chars().count(), 1024);
        assert!(text_prompt(&json!({}), "").is_err());
    }

    #[test]
    fn accepts_only_normalized_design_fields() {
        assert!(validate(json!({"height_mm":152,"material":" PLA "})).is_ok());
        assert!(validate(json!({"height_mm":"6 in"})).is_err());
        assert!(validate(json!({"credit_balance":500})).is_err());
        assert!(validate(json!({"quantity":100})).is_err());
    }
}
