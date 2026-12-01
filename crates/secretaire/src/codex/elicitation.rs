use std::collections::{BTreeMap, HashSet};

use anyhow::{ensure, Context, Result};
use fuzukue_proto::{Question, QuestionAnswer, QuestionOption};
use serde_json::{json, Map, Value};

use crate::questions::QuestionReply;

pub(crate) struct Form {
    pub questions: Vec<Question>,
    schema: Value,
    opaque: bool,
}

impl Form {
    pub(super) fn parse(params: &Value) -> Result<Self> {
        let server = params["serverName"].as_str().context("Missing MCP server name")?;
        let message = params["message"].as_str().context("Missing elicitation message")?;
        let schema = params.get("requestedSchema").context("Missing elicitation schema")?;
        let opaque = params["mode"] != "form";
        let questions = if opaque {
            // OpenAI extensions carry arbitrary JSON rather than the standard primitive fields.
            vec![Question {
                id: "content".into(),
                header: Some(server.into()),
                question: format!("{message}\nEnter a JSON value matching this schema:\n{schema}"),
                options: Vec::new(),
                multi_select: false,
                allow_other: true,
                secret: false,
                optional: false,
                preserve_text: false,
                allow_empty: false,
            }]
        } else {
            ensure!(schema["type"] == "object", "Expected an object schema");
            let properties = schema["properties"].as_object().context("Missing form properties")?;
            let required: HashSet<_> = schema["required"].as_array().into_iter().flatten()
                .filter_map(Value::as_str).collect();
            ensure!(required.iter().all(|key| properties.contains_key(*key)), "Unknown required field");
            let mut questions = properties.iter()
                .map(|(name, field)| field_question(name, field, !required.contains(name.as_str())))
                .collect::<Result<Vec<_>>>()?;
            if let Some(first) = questions.first_mut() {
                first.question = format!("{message}\n\n{}\n{}", first.header.take().unwrap_or_default(), first.question);
                first.header = Some(server.into());
            }
            questions
        };
        Ok(Self { questions, schema: schema.clone(), opaque })
    }

    pub(crate) fn content(&self, answers: &BTreeMap<String, QuestionAnswer>) -> Result<Value> {
        if self.opaque {
            let text = answers.get("content").and_then(|answer| answer.text.as_deref())
                .context("Missing JSON form content")?;
            let content: Value = serde_json::from_str(text).context("Enter valid JSON for the form")?;
            if let Some(kind) = self.schema["type"].as_str() {
                ensure!(matches_type(kind, &content), "Expected JSON of type {kind}");
            }
            return Ok(content);
        }

        self.questions.iter().filter_map(|question| {
            let answer = answers.get(&question.id)?;
            let schema = &self.schema["properties"][&question.id];
            Some(field_value(schema, answer)
                .with_context(|| format!("Invalid answer for {}", question.id))
                .map(|value| (question.id.clone(), value)))
        }).collect::<Result<Map<_, _>>>().map(Value::Object)
    }
}

fn field_question(name: &str, schema: &Value, optional: bool) -> Result<Question> {
    let kind = schema["type"].as_str().context("Missing form field type")?;
    ensure!(matches!(kind, "string" | "boolean" | "number" | "integer" | "array"), "Unsupported form field type");
    let values = if kind == "array" { &schema["items"] } else { schema };
    let choices = if kind == "boolean" {
        vec![option("true", "True"), option("false", "False")]
    } else if let Some(entries) = values["oneOf"].as_array().or_else(|| values["anyOf"].as_array()) {
        entries.iter().map(|entry| {
            let value = entry["const"].as_str().context("Missing option value")?;
            Ok(option(value, entry["title"].as_str().unwrap_or(value)))
        }).collect::<Result<Vec<_>>>()?
    } else if let Some(entries) = values["enum"].as_array() {
        entries.iter().enumerate().map(|(i, entry)| {
            let value = entry.as_str().context("Invalid option value")?;
            let label = values["enumNames"].get(i).and_then(Value::as_str).unwrap_or(value);
            Ok(option(value, label))
        }).collect::<Result<Vec<_>>>()?
    } else {
        Vec::new()
    };
    let is_choice = values.get("enum").is_some() || values.get("oneOf").is_some() || values.get("anyOf").is_some();
    let allow_other = matches!(kind, "number" | "integer") || kind == "string" && !is_choice;
    let allow_empty = kind == "array" && schema["minItems"].as_u64().unwrap_or(0) == 0
        || kind == "string" && allow_other && schema["minLength"].as_u64().unwrap_or(0) == 0
            && schema["format"].is_null();
    let title = schema["title"].as_str().unwrap_or(name);
    let mut prompt = schema["description"].as_str().unwrap_or("").to_owned();
    let format = schema["format"].as_str().or(matches!(kind, "number" | "integer").then_some(kind));
    if let Some(format) = format {
        if !prompt.is_empty() {
            prompt.push('\n');
        }
        prompt.push_str(format);
    }
    Ok(Question {
        id: name.into(), header: Some(title.into()), question: prompt,
        options: choices, multi_select: kind == "array", allow_other, secret: false,
        optional, preserve_text: kind == "string" && allow_other, allow_empty,
    })
}

fn option(value: &str, label: &str) -> QuestionOption {
    QuestionOption { id: value.into(), label: label.into(), description: None }
}

fn field_value(schema: &Value, answer: &QuestionAnswer) -> Result<Value> {
    let kind = schema["type"].as_str().unwrap_or_default();
    let text = || answer.text.as_deref().context("Enter a value");
    let choice = || answer.selected.first().context("Select a value");
    match kind {
        "boolean" => Ok(json!(choice()?.parse::<bool>()?)),
        "number" | "integer" => {
            let value: Value = serde_json::from_str(text()?.trim()).context("Enter a JSON number")?;
            ensure!(matches_type(kind, &value), "Expected {kind}");
            let number = value.as_f64().context("Expected a number")?;
            ensure!(schema["minimum"].as_f64().is_none_or(|min| number >= min), "Below the minimum");
            ensure!(schema["maximum"].as_f64().is_none_or(|max| number <= max), "Above the maximum");
            Ok(value)
        }
        "array" => {
            let len = answer.selected.len() as u64;
            ensure!(schema["minItems"].as_u64().is_none_or(|min| len >= min), "Select more items");
            ensure!(schema["maxItems"].as_u64().is_none_or(|max| len <= max), "Select fewer items");
            Ok(json!(answer.selected))
        }
        "string" => {
            if let Some(selected) = answer.selected.first() {
                return Ok(json!(selected));
            }
            let text = text()?;
            let len = text.chars().count() as u64;
            ensure!(schema["minLength"].as_u64().is_none_or(|min| len >= min), "Text is too short");
            ensure!(schema["maxLength"].as_u64().is_none_or(|max| len <= max), "Text is too long");
            let valid = match schema["format"].as_str() {
                Some("uri") => url::Url::parse(text).is_ok(),
                Some("date") => chrono::NaiveDate::parse_from_str(text, "%Y-%m-%d").is_ok(),
                Some("date-time") => chrono::DateTime::parse_from_rfc3339(text).is_ok(),
                Some("email") => text.rsplit_once('@').is_some_and(|(local, domain)| {
                    !local.is_empty() && !domain.is_empty() && !text.chars().any(char::is_whitespace)
                }),
                _ => true,
            };
            ensure!(valid, "Does not match the requested format");
            Ok(json!(text))
        }
        _ => anyhow::bail!("Unsupported form field type"),
    }
}

fn matches_type(kind: &str, value: &Value) -> bool {
    match kind {
        "object" => value.is_object(),
        "array" => value.is_array(),
        "string" => value.is_string(),
        "boolean" => value.is_boolean(),
        "number" => value.is_number(),
        "integer" => value.is_i64() || value.is_u64() || value.as_f64().is_some_and(|num| num.fract() == 0.0),
        "null" => value.is_null(),
        _ => true,
    }
}

pub(super) fn response(id: Value, action: &str, content: Option<Value>) -> Value {
    json!({ "jsonrpc": "2.0", "id": id, "result": { "action": action, "content": content } })
}

pub(super) fn form_response(id: Value, reply: QuestionReply) -> Value {
    match reply {
        QuestionReply::Answered(_, content) => response(id, "accept", content),
        QuestionReply::Dismissed => response(id, "decline", None),
        QuestionReply::Cancelled => response(id, "cancel", None),
    }
}
