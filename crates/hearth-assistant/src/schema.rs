//! A small JSON Schema checker for tool inputs.
//!
//! No provider promises that a tool call matches its schema, and small local
//! models often miss. This runs before any tool does, and its messages go
//! back to the model so it can correct itself.

use serde_json::Value;

pub fn validate(schema: &Value, value: &Value) -> Result<(), String> {
    check(schema, value, "input")
}

fn check(schema: &Value, value: &Value, path: &str) -> Result<(), String> {
    if let Some(allowed) = schema.get("enum").and_then(Value::as_array)
        && !allowed.iter().any(|item| item == value)
    {
        let allowed: Vec<String> = allowed.iter().map(Value::to_string).collect();
        return Err(format!("{path} must be one of {}", allowed.join(", ")));
    }
    let Some(kind) = schema.get("type").and_then(Value::as_str) else {
        return Ok(());
    };
    match kind {
        "object" => check_object(schema, value, path),
        "string" => check_string(schema, value, path),
        "integer" => check_integer(schema, value, path),
        "number" => check_number(schema, value, path),
        "boolean" => match value {
            Value::Bool(_) => Ok(()),
            _ => Err(format!("{path} must be true or false")),
        },
        "array" => check_array(schema, value, path),
        "null" => match value {
            Value::Null => Ok(()),
            _ => Err(format!("{path} must be null")),
        },
        _ => Ok(()),
    }
}

fn check_object(schema: &Value, value: &Value, path: &str) -> Result<(), String> {
    let Value::Object(map) = value else {
        return Err(format!("{path} must be an object"));
    };
    if let Some(required) = schema.get("required").and_then(Value::as_array) {
        for key in required {
            let Some(name) = key.as_str() else { continue };
            if !map.contains_key(name) {
                return Err(format!("{path}.{name} is missing"));
            }
        }
    }
    let props = schema.get("properties").and_then(Value::as_object);
    let additional = schema
        .get("additionalProperties")
        .and_then(Value::as_bool)
        .unwrap_or(true);
    for (key, child) in map {
        match props.and_then(|props| props.get(key)) {
            Some(child_schema) => check(child_schema, child, &format!("{path}.{key}"))?,
            None if !additional => return Err(format!("{path}.{key} isn't something this tool takes")),
            None => {}
        }
    }
    Ok(())
}

fn check_string(schema: &Value, value: &Value, path: &str) -> Result<(), String> {
    let Value::String(text) = value else {
        return Err(format!("{path} must be text"));
    };
    let len = text.chars().count();
    if let Some(min) = schema.get("minLength").and_then(Value::as_u64)
        && len < min as usize
    {
        return Err(format!("{path} is too short"));
    }
    if let Some(max) = schema.get("maxLength").and_then(Value::as_u64)
        && len > max as usize
    {
        return Err(format!("{path} is too long"));
    }
    Ok(())
}

fn check_integer(schema: &Value, value: &Value, path: &str) -> Result<(), String> {
    let Some(number) = value.as_i64() else {
        return Err(format!("{path} must be a whole number"));
    };
    if let Some(min) = schema.get("minimum").and_then(Value::as_i64)
        && number < min
    {
        return Err(format!("{path} is too small"));
    }
    if let Some(max) = schema.get("maximum").and_then(Value::as_i64)
        && number > max
    {
        return Err(format!("{path} is too large"));
    }
    Ok(())
}

fn check_number(schema: &Value, value: &Value, path: &str) -> Result<(), String> {
    let Some(number) = value.as_f64() else {
        return Err(format!("{path} must be a number"));
    };
    if let Some(min) = schema.get("minimum").and_then(Value::as_f64)
        && number < min
    {
        return Err(format!("{path} is too small"));
    }
    if let Some(max) = schema.get("maximum").and_then(Value::as_f64)
        && number > max
    {
        return Err(format!("{path} is too large"));
    }
    Ok(())
}

fn check_array(schema: &Value, value: &Value, path: &str) -> Result<(), String> {
    let Value::Array(items) = value else {
        return Err(format!("{path} must be a list"));
    };
    if let Some(max) = schema.get("maxItems").and_then(Value::as_u64)
        && items.len() > max as usize
    {
        return Err(format!("{path} has too many items"));
    }
    if let Some(item_schema) = schema.get("items") {
        for (index, item) in items.iter().enumerate() {
            check(item_schema, item, &format!("{path}[{index}]"))?;
        }
    }
    Ok(())
}
