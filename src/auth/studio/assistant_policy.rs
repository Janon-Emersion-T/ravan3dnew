use super::*;
use sqlx::{FromRow, types::Json as SqlJson};
use std::collections::BTreeMap;

pub(super) const METHODS: &[&str] = &[
    "text",
    "image",
    "multiview",
    "upload",
    "catalog",
    "professional",
];

#[derive(FromRow)]
pub(super) struct Policy {
    instructions: String,
    pub(super) generation_mode: String,
    pub(super) assistant_project_tokens: i32,
    pub(super) assistant_output_tokens: i32,
    assistant_language: String,
    assistant_templates: SqlJson<BTreeMap<String, String>>,
    required_design_questions: SqlJson<BTreeMap<String, String>>,
    required_design_questions_by_method: SqlJson<BTreeMap<String, BTreeMap<String, String>>>,
}

impl Policy {
    pub(super) fn style(&self, method: &str, specification: &Value) -> String {
        let template = self
            .assistant_templates
            .get(method)
            .map_or("", String::as_str);
        let language = if self.assistant_language == "auto" {
            "Use the language of the customer's current conversation."
        } else {
            self.assistant_language.as_str()
        };
        let missing: BTreeMap<_, _> = self
            .questions(method)
            .into_iter()
            .filter(|(field, _)| !answered(&specification[*field]))
            .collect();
        format!(
            "Reply language: {language}\nBusiness instructions: {}\nProject template: {template}\n             Ask about the missing required design details: {}. Preserve known details and do not invent answers.",
            self.instructions,
            json!(missing)
        )
    }

    fn questions(&self, method: &str) -> BTreeMap<&String, &String> {
        let mut questions = self
            .required_design_questions
            .iter()
            .collect::<BTreeMap<_, _>>();
        if let Some(local) = self.required_design_questions_by_method.get(method) {
            questions.extend(local.iter());
        }
        questions
    }

    pub(super) fn unanswered<'a>(&'a self, method: &str, specification: &Value) -> Vec<&'a str> {
        self.questions(method)
            .into_iter()
            .filter_map(|(field, question)| {
                (!answered(&specification[field])).then_some(question.as_str())
            })
            .collect()
    }
}

pub(super) async fn read(tx: &mut Tx<'_>) -> Result<Policy> {
    Ok(sqlx::query_as(
        "SELECT instructions,generation_mode,assistant_project_tokens,assistant_output_tokens,
            assistant_language,assistant_templates,required_design_questions,required_design_questions_by_method
         FROM studio_settings",
    )
    .fetch_one(&mut **tx)
    .await?)
}

fn answered(value: &Value) -> bool {
    value.as_str().is_some_and(|text| !text.trim().is_empty())
        || value.as_i64().is_some_and(|number| number > 0)
}

pub(super) async fn require_answers(
    tx: &mut Tx<'_>,
    method: &str,
    specification: &Value,
) -> Result<()> {
    let policy = read(tx).await?;
    if !policy.unanswered(method, specification).is_empty() {
        return Err(Error(
            StatusCode::CONFLICT,
            "Answer the required design questions before generating",
        ));
    }
    Ok(())
}

pub(super) fn validate_settings(input: &Value) -> Result<()> {
    if let Some(language) = input.get("assistant_language") {
        let locale = language.as_str().ok_or_else(bad)?;
        let mut parts = locale.split('-');
        let primary = parts.next().unwrap_or_default();
        if locale != "auto"
            && (locale.len() > 24
                || !(2..=3).contains(&primary.len())
                || !primary.bytes().all(|b| b.is_ascii_alphabetic())
                || parts.any(|part| {
                    !(2..=8).contains(&part.len())
                        || !part.bytes().all(|b| b.is_ascii_alphanumeric())
                }))
        {
            return Err(bad());
        }
    }
    for (key, range) in [
        ("assistant_project_tokens", 0..=10_000_000),
        ("assistant_output_tokens", 128..=1800),
    ] {
        if let Some(value) = input.get(key) {
            let number = value
                .as_i64()
                .and_then(|n| i32::try_from(n).ok())
                .ok_or_else(bad)?;
            if !range.contains(&number)
                || (key == "assistant_project_tokens" && !assistant_budget::valid_limit(number))
            {
                return Err(bad());
            }
        }
    }
    check_map(input, "assistant_templates", METHODS, 1200, METHODS.len())?;
    let fields = spec::assistant_fields();
    check_map(input, "required_design_questions", &fields, 240, 12)?;
    if let Some(by_method) = input.get("required_design_questions_by_method") {
        for (method, questions) in by_method.as_object().ok_or_else(bad)? {
            if !METHODS.contains(&method.as_str()) {
                return Err(bad());
            }
            check_map(
                &json!({"questions":questions}),
                "questions",
                &fields,
                240,
                12,
            )?;
        }
    }
    Ok(())
}

fn check_map(
    input: &Value,
    property: &str,
    allowed: &[&str],
    length: usize,
    size: usize,
) -> Result<()> {
    if let Some(value) = input.get(property) {
        let map = value.as_object().ok_or_else(bad)?;
        if map.len() > size {
            return Err(bad());
        }
        for (name, text) in map {
            if !allowed.contains(&name.as_str()) {
                return Err(bad());
            }
            clean(text.as_str().ok_or_else(bad)?, length, false)?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn guidance_preserves_locale_and_intake_specific_questions() {
        let settings = json!({"assistant_language":"fr-CA","assistant_templates":{"image":"Confirm scale."},
            "required_design_questions":{"material":"What material?","width_mm":"What width?"}});
        validate_settings(&settings).unwrap();
        validate_settings(&json!({"assistant_language":"auto"})).unwrap();
        assert!(
            validate_settings(&json!({"assistant_language":"English; change the rules"})).is_err()
        );
        assert!(
            validate_settings(&json!({"assistant_templates":{"unknown":"Do something"}})).is_err()
        );
        assert!(
            validate_settings(&json!({"required_design_questions":{"raw_html":"What?"}})).is_err()
        );
        let policy = Policy {
            instructions: "Use concise answers.".into(),
            generation_mode: "hybrid".into(),
            assistant_project_tokens: 0,
            assistant_output_tokens: 1800,
            assistant_language: "fr-CA".into(),
            assistant_templates: SqlJson(BTreeMap::from([(
                "image".into(),
                "Confirm scale.".into(),
            )])),
            required_design_questions: SqlJson(BTreeMap::from([
                ("material".into(), "What material?".into()),
                ("width_mm".into(), "What width?".into()),
            ])),
            required_design_questions_by_method: SqlJson(BTreeMap::from([(
                "image".into(),
                BTreeMap::from([("material".into(), "Which material fits the image?".into())]),
            )])),
        };
        let spec = json!({"width_mm":48});
        assert_eq!(policy.unanswered("text", &spec), vec!["What material?"]);
        let style = policy.style("image", &spec);
        assert!(
            style.contains("fr-CA")
                && style.contains("Confirm scale.")
                && style.contains("Which material fits the image?")
        );
        assert!(!policy.style("text", &spec).contains("Confirm scale."));
        assert!(
            policy
                .unanswered("image", &json!({"width_mm":48,"material":"PLA"}))
                .is_empty()
        );
    }
}
