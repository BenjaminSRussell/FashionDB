//! `standardization/validate_rules.py`: validate a rule against `schema.json`
//! (type, enum, required, additionalProperties=false, minItems, minLength only).

use crate::pyutil::*;
use serde_json::Value;

/// The schema shipped with the original code (byte-identical copy).
pub const SCHEMA_JSON: &str = include_str!("../resources/schema.json");

pub fn load_schema() -> Value {
    serde_json::from_str(SCHEMA_JSON).expect("embedded schema.json is valid")
}

fn type_ok(value: &Value, expected: Option<&Value>) -> bool {
    match expected {
        None => true,
        Some(Value::Array(list)) => list.iter().any(|t| type_ok(value, Some(t))),
        Some(Value::String(t)) => match t.as_str() {
            "object" => value.is_object(),
            "array" => value.is_array(),
            "string" => value.is_string(),
            "number" => matches!(value, Value::Number(_)),
            "integer" => matches!(value, Value::Number(n) if !n.is_f64()),
            "boolean" => value.is_boolean(),
            "null" => value.is_null(),
            _ => true,
        },
        // Python: mapping.get(<unhashable/other>) -> None -> True
        Some(_) => true,
    }
}

/// `validate_against_schema(instance, schema, path)`.
pub fn validate_against_schema(instance: &Value, schema: &Value, path: &str) -> Vec<String> {
    let mut errors = vec![];
    if let Some(t) = schema.get("type") {
        if !type_ok(instance, Some(t)) {
            errors.push(format!(
                "{path}: expected type {}, got {}",
                py_str(t),
                py_type_name(instance)
            ));
            return errors;
        }
    }
    if let Some(Value::Array(en)) = schema.get("enum") {
        if !en.iter().any(|e| py_eq(e, instance)) {
            errors.push(format!("{path}: value {} not in enum", py_repr(instance)));
        }
    }
    let stype = schema.get("type").and_then(Value::as_str);
    if stype == Some("object") {
        if let Some(obj) = instance.as_object() {
            if let Some(Value::Array(req)) = schema.get("required") {
                for key in req.iter().filter_map(Value::as_str) {
                    if !obj.contains_key(key) {
                        errors.push(format!(
                            "{path}: missing required property {}",
                            py_str_repr(key)
                        ));
                    }
                }
            }
            let empty = serde_json::Map::new();
            let props = schema
                .get("properties")
                .and_then(Value::as_object)
                .unwrap_or(&empty);
            if schema.get("additionalProperties") == Some(&Value::Bool(false)) {
                for key in obj.keys() {
                    if !props.contains_key(key) {
                        errors.push(format!(
                            "{path}: additional property {} not allowed",
                            py_str_repr(key)
                        ));
                    }
                }
            }
            for (key, sub) in props {
                if let Some(v) = obj.get(key) {
                    errors.extend(validate_against_schema(v, sub, &format!("{path}.{key}")));
                }
            }
        }
    }
    if stype == Some("array") {
        if let Some(arr) = instance.as_array() {
            if let Some(m) = schema.get("minItems").and_then(Value::as_u64) {
                if (arr.len() as u64) < m {
                    errors.push(format!("{path}: array shorter than minItems={m}"));
                }
            }
            if let Some(item_schema @ Value::Object(_)) = schema.get("items") {
                for (i, item) in arr.iter().enumerate() {
                    errors.extend(validate_against_schema(
                        item,
                        item_schema,
                        &format!("{path}[{i}]"),
                    ));
                }
            }
        }
    }
    if let (Some(m), Some(s)) = (
        schema.get("minLength").and_then(Value::as_u64),
        instance.as_str(),
    ) {
        if (char_len(s) as u64) < m {
            errors.push(format!("{path}: string shorter than minLength={m}"));
        }
    }
    errors
}

/// `validate_rule(rule, schema=None)`.
pub fn validate_rule(rule: &Value, schema: Option<&Value>) -> Vec<String> {
    match schema {
        Some(s) => validate_against_schema(rule, s, "$"),
        None => validate_against_schema(rule, &load_schema(), "$"),
    }
}
