//! Small JSON / Python-compatibility helpers shared by the core modules.

use serde_json::{Map, Number, Value};

/// Round a floating point value the same way Python's `round(value, digits)`
/// does for ordinary finite numbers (ties-to-even on the exact binary value)
/// and return it as an `f64` so serde_json emits the shortened decimal form.
pub fn round_n(value: f64, digits: usize) -> f64 {
    if !value.is_finite() {
        return value;
    }
    let text = format!("{:.*}", digits, value);
    text.parse::<f64>().unwrap_or(value)
}

pub fn round4(value: f64) -> f64 {
    round_n(value, 4)
}

pub fn round6(value: f64) -> f64 {
    round_n(value, 6)
}

pub fn round8(value: f64) -> f64 {
    round_n(value, 8)
}

/// Convert a finite f64 into a JSON number, falling back to null for
/// non-finite values (Python's json module would emit NaN/Infinity, which is
/// not valid JSON; valid geometry never produces them).
pub fn json_f64(value: f64) -> Value {
    match Number::from_f64(value) {
        Some(number) => Value::Number(number),
        None => Value::Null,
    }
}

pub fn json_i64(value: i64) -> Value {
    Value::Number(Number::from(value))
}

pub fn json_usize(value: usize) -> Value {
    Value::Number(Number::from(value as u64))
}

pub fn json_f64_opt(value: Option<f64>) -> Value {
    match value {
        Some(v) => json_f64(v),
        None => Value::Null,
    }
}

pub fn json_string_opt(value: Option<&str>) -> Value {
    match value {
        Some(v) => Value::String(v.to_string()),
        None => Value::Null,
    }
}

/// Python truthiness for JSON values.
pub fn py_truthy(value: &Value) -> bool {
    match value {
        Value::Null => false,
        Value::Bool(v) => *v,
        Value::Number(number) => number.as_f64().map(|v| v != 0.0).unwrap_or(true),
        Value::String(text) => !text.is_empty(),
        Value::Array(items) => !items.is_empty(),
        Value::Object(map) => !map.is_empty(),
    }
}

pub fn as_object<'a>(value: &'a Value, context: &str) -> Result<&'a Map<String, Value>, String> {
    value
        .as_object()
        .ok_or_else(|| format!("{context} must be an object"))
}

pub fn get_field<'a>(value: &'a Value, key: &str) -> Option<&'a Value> {
    value.as_object().and_then(|map| map.get(key))
}

pub fn require_field<'a>(value: &'a Value, key: &str) -> Result<&'a Value, String> {
    get_field(value, key).ok_or_else(|| format!("missing required field {key:?}"))
}

pub fn py_float(value: &Value) -> Result<f64, String> {
    match value {
        Value::Number(number) => number
            .as_f64()
            .ok_or_else(|| "number cannot be represented as float".to_string()),
        Value::String(text) => parse_py_float(text),
        Value::Bool(flag) => Ok(if *flag { 1.0 } else { 0.0 }),
        Value::Null => Err("cannot convert null to float".to_string()),
        Value::Array(_) | Value::Object(_) => {
            Err("cannot convert container to float".to_string())
        }
    }
}

fn parse_py_float(text: &str) -> Result<f64, String> {
    let trimmed = text.trim();
    let lower = trimmed.to_ascii_lowercase();
    match lower.as_str() {
        "nan" | "+nan" | "-nan" => return Ok(f64::NAN),
        "inf" | "+inf" | "infinity" | "+infinity" => return Ok(f64::INFINITY),
        "-inf" | "-infinity" => return Ok(f64::NEG_INFINITY),
        _ => {}
    }
    trimmed
        .parse::<f64>()
        .map_err(|_| format!("could not convert string to float: {text:?}"))
}

pub fn py_int(value: &Value) -> Result<i64, String> {
    match value {
        Value::Number(number) => {
            if let Some(i) = number.as_i64() {
                return Ok(i);
            }
            if let Some(u) = number.as_u64() {
                return i64::try_from(u).map_err(|_| "integer out of range".to_string());
            }
            let f = number
                .as_f64()
                .ok_or_else(|| "invalid number".to_string())?;
            if !f.is_finite() {
                return Err("cannot convert non-finite float to int".to_string());
            }
            Ok(f.trunc() as i64)
        }
        Value::String(text) => text
            .trim()
            .parse::<i64>()
            .map_err(|_| format!("invalid literal for int(): {text:?}")),
        Value::Bool(flag) => Ok(if *flag { 1 } else { 0 }),
        Value::Null => Err("cannot convert null to int".to_string()),
        Value::Array(_) | Value::Object(_) => {
            Err("cannot convert container to int".to_string())
        }
    }
}

pub fn py_i32(value: &Value) -> Result<i32, String> {
    let n = py_int(value)?;
    i32::try_from(n).map_err(|_| format!("integer out of range: {n}"))
}

pub fn py_usize(value: &Value) -> Result<usize, String> {
    let n = py_int(value)?;
    usize::try_from(n).map_err(|_| format!("invalid non-negative index: {n}"))
}

pub fn py_str(value: &Value) -> String {
    match value {
        Value::String(text) => text.clone(),
        Value::Null => "None".to_string(),
        Value::Bool(true) => "True".to_string(),
        Value::Bool(false) => "False".to_string(),
        Value::Number(number) => number.to_string(),
        Value::Array(_) | Value::Object(_) => value.to_string(),
    }
}

pub fn field_float(value: &Value, key: &str, default: f64) -> Result<f64, String> {
    match get_field(value, key) {
        Some(v) => py_float(v),
        None => Ok(default),
    }
}

pub fn field_required_float(value: &Value, key: &str) -> Result<f64, String> {
    py_float(require_field(value, key)?)
}

pub fn field_int(value: &Value, key: &str, default: i32) -> Result<i32, String> {
    match get_field(value, key) {
        Some(v) => py_i32(v),
        None => Ok(default),
    }
}

pub fn field_required_int(value: &Value, key: &str) -> Result<i32, String> {
    py_i32(require_field(value, key)?)
}

pub fn field_string(value: &Value, key: &str, default: &str) -> Result<String, String> {
    match get_field(value, key) {
        Some(v) => Ok(py_str(v)),
        None => Ok(default.to_string()),
    }
}

pub fn field_required_string(value: &Value, key: &str) -> Result<String, String> {
    Ok(py_str(require_field(value, key)?))
}

/// Parse `[[x, y], ...]` strictly: each item must be a two-element numeric
/// array (mirrors the Python list comprehensions used by `from_dict`).
pub fn parse_points(value: &Value, context: &str) -> Result<Vec<[f64; 2]>, String> {
    let items = value
        .as_array()
        .ok_or_else(|| format!("{context} must be a list of points"))?;
    let mut out = Vec::with_capacity(items.len());
    for (index, item) in items.iter().enumerate() {
        let pair = item
            .as_array()
            .ok_or_else(|| format!("{context}[{index}] must be a two-element list"))?;
        if pair.len() != 2 {
            return Err(format!(
                "{context}[{index}] must have exactly 2 coordinates, got {}",
                pair.len()
            ));
        }
        out.push([py_float(&pair[0])?, py_float(&pair[1])?]);
    }
    Ok(out)
}

pub fn parse_point2(value: &Value, context: &str) -> Result<[f64; 2], String> {
    let pair = value
        .as_array()
        .ok_or_else(|| format!("{context} must be a two-element list"))?;
    if pair.len() < 2 {
        return Err(format!("{context} must have at least 2 coordinates"));
    }
    Ok([py_float(&pair[0])?, py_float(&pair[1])?])
}

pub fn parse_indices(value: &Value, context: &str) -> Result<Vec<usize>, String> {
    let items = value
        .as_array()
        .ok_or_else(|| format!("{context} must be a list of indices"))?;
    let mut out = Vec::with_capacity(items.len());
    for item in items {
        out.push(py_usize(item)?);
    }
    Ok(out)
}

/// Serialize a value exactly like Python's
/// `json.dump(data, ensure_ascii=False, indent=2)` (UTF-8, two-space indent,
/// no trailing newline).
pub fn to_pretty_json(data: &Value) -> Result<String, String> {
    serde_json::to_string_pretty(data).map_err(|err| err.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rounding_matches_python_half_even() {
        assert_eq!(round_n(2.675, 2), 2.67);
        assert_eq!(round_n(0.5, 0), 0.0);
        assert_eq!(round_n(1.5, 0), 2.0);
        assert_eq!(round_n(123.4565, 3), 123.457);
        assert_eq!(round_n(-0.0, 6).to_bits(), (-0.0f64).to_bits());
    }

    #[test]
    fn python_numeric_conversions() {
        assert_eq!(py_float(&Value::String(" 1.5 ".into())).unwrap(), 1.5);
        assert_eq!(py_int(&Value::String(" 3 ".into())).unwrap(), 3);
        assert_eq!(py_int(&serde_json::json!(2.9)).unwrap(), 2);
        assert_eq!(py_int(&serde_json::json!(-2.9)).unwrap(), -2);
        assert_eq!(py_str(&Value::Null), "None");
        assert_eq!(py_str(&Value::Bool(true)), "True");
    }
}
