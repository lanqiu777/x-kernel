//! Local validation for the supported JSON Schema subset. Schema references
//! and composition are rejected at registration, never fetched from a URI.
use anyhow::{Context, Result, bail, ensure};
use serde_json::Value;

pub(crate) fn check(schema: &Value) -> Result<()> {
    let obj = schema.as_object().context("expected schema object")?;
    for key in obj.keys() {
        ensure!(
            matches!(
                key.as_str(),
                "type"
                    | "properties"
                    | "items"
                    | "enum"
                    | "required"
                    | "additionalProperties"
                    | "description"
                    | "title"
                    | "default"
                    | "examples"
                    | "$schema"
            ),
            "unsupported schema keyword {key}"
        );
    }
    ensure!(
        matches!(
            schema["type"].as_str(),
            Some("object" | "string" | "array" | "number" | "integer" | "boolean" | "null")
        ),
        "invalid schema type"
    );
    if let Some(properties) = obj.get("properties") {
        for sub in properties
            .as_object()
            .context("invalid properties")?
            .values()
        {
            check(sub)?;
        }
    }
    if let Some(required) = obj.get("required") {
        ensure!(
            required
                .as_array()
                .context("invalid required")?
                .iter()
                .all(Value::is_string),
            "invalid required field"
        );
    }
    if let Some(extra) = obj.get("additionalProperties") {
        ensure!(extra.is_boolean(), "invalid additionalProperties");
    }
    if let Some(items) = obj.get("items") {
        check(items)?;
    }
    if let Some(values) = obj.get("enum") {
        ensure!(values.is_array(), "invalid enum");
    }
    Ok(())
}

pub(crate) fn validate(schema: &Value, v: &Value) -> Result<()> {
    if let Some(values) = schema["enum"].as_array() {
        ensure!(values.contains(v), "value outside enum");
    }
    match schema["type"].as_str() {
        Some("object") => {
            let obj = v.as_object().context("expected object")?;
            for key in schema["required"].as_array().into_iter().flatten() {
                ensure!(
                    obj.contains_key(key.as_str().context("invalid required field")?),
                    "missing {key}"
                );
            }
            for (name, value) in obj {
                if let Some(sub) = schema["properties"].get(name) {
                    validate(sub, value).with_context(|| format!("field {name}"))?;
                } else {
                    ensure!(schema["additionalProperties"] != false, "unknown argument");
                }
            }
        }
        Some("array") => {
            let array = v.as_array().context("expected array")?;
            if let Some(sub) = schema.get("items") {
                for value in array {
                    validate(sub, value)?;
                }
            }
        }
        Some("number") => ensure!(v.is_number(), "expected number"),
        Some("integer") => ensure!(v.is_i64() || v.is_u64(), "expected integer"),
        Some("string") => ensure!(v.is_string(), "expected string"),
        Some("boolean") => ensure!(v.is_boolean(), "expected boolean"),
        Some("null") => ensure!(v.is_null(), "expected null"),
        _ => bail!("unsupported schema type"),
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn nested_schema_checks() -> Result<()> {
        let spec = json!({"type":"object","additionalProperties":false,"properties":{
            "items":{"type":"array","items":{"type":"integer","enum":[1,2,3]}}
        }});
        check(&spec)?;
        validate(&spec, &json!({"items":[1,2]}))?;
        assert!(validate(&spec, &json!({"items":[1,4]})).is_err());
        assert!(validate(&spec, &json!({"items":"x"})).is_err());
        assert!(validate(&spec, &json!({"foo":false})).is_err());
        assert!(check(&json!({"type":"object","$ref":"file:example"})).is_err());
        Ok(())
    }
}
