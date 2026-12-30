use std::collections::HashMap;
use std::path::Path;
use std::time::UNIX_EPOCH;

use lumbarlabel_core::geometry;
use lumbarlabel_core::models::VERTEBRAE;
use serde_json::{Map, Number, Value};

#[derive(Debug, Clone)]
pub struct ApiError {
    pub status: u16,
    pub message: String,
    pub detail: String,
}

impl ApiError {
    pub fn new(status: u16, message: impl Into<String>, detail: impl Into<String>) -> Self {
        let message = message.into();
        let mut detail = detail.into();
        if detail.is_empty() {
            detail = message.clone();
        }
        Self {
            status,
            message,
            detail,
        }
    }
    pub fn bad_request(message: impl Into<String>, detail: impl Into<String>) -> Self {
        Self::new(400, message, detail)
    }
    pub fn not_found(message: impl Into<String>, detail: impl Into<String>) -> Self {
        Self::new(404, message, detail)
    }
    pub fn conflict(message: impl Into<String>, detail: impl Into<String>) -> Self {
        Self::new(409, message, detail)
    }
    pub fn internal(message: impl Into<String>, detail: impl Into<String>) -> Self {
        Self::new(500, message, detail)
    }
}

impl std::fmt::Display for ApiError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}: {}", self.status, self.message)
    }
}
impl std::error::Error for ApiError {}

pub type ApiResult<T> = Result<T, ApiError>;
pub type Query = HashMap<String, Vec<String>>;
pub type Body = Map<String, Value>;

pub fn parse_query(raw: Option<&str>) -> Query {
    let mut out: Query = HashMap::new();
    let Some(raw) = raw else { return out };
    for (key, value) in url::form_urlencoded::parse(raw.as_bytes()) {
        out.entry(key.into_owned())
            .or_default()
            .push(value.into_owned());
    }
    out
}

pub fn query_value(
    query: &Query,
    name: &str,
    required: bool,
    default: Option<&str>,
) -> ApiResult<Option<String>> {
    let values = query.get(name);
    let Some(values) = values else {
        if required {
            return Err(ApiError::bad_request(
                format!("missing required query parameter: {name}"),
                format!("query parameter '{name}' is required"),
            ));
        }
        return Ok(default.map(str::to_string));
    };
    let Some(value) = values.last() else {
        if required {
            return Err(ApiError::bad_request(
                format!("missing required query parameter: {name}"),
                format!("query parameter '{name}' is required"),
            ));
        }
        return Ok(default.map(str::to_string));
    };
    if value.is_empty() {
        if required {
            return Err(ApiError::bad_request(
                format!("missing required query parameter: {name}"),
                format!("query parameter '{name}' must not be empty"),
            ));
        }
        return Ok(default.map(str::to_string));
    }
    Ok(Some(value.clone()))
}

pub fn query_int(query: &Query, name: &str, default: Option<i64>) -> ApiResult<Option<i64>> {
    let raw = query_value(query, name, false, None)?;
    let Some(raw) = raw else { return Ok(default) };
    raw.trim().parse::<i64>().map(Some).map_err(|_| {
        ApiError::bad_request(
            format!("query parameter '{name}' must be an integer"),
            format!("got '{raw}'"),
        )
    })
}

pub fn query_bool(query: &Query, name: &str, default: Option<bool>) -> ApiResult<Option<bool>> {
    let raw = query_value(query, name, false, None)?;
    let Some(raw) = raw else { return Ok(default) };
    match raw.trim().to_ascii_lowercase().as_str() {
        "1" | "true" | "yes" | "on" => Ok(Some(true)),
        "0" | "false" | "no" | "off" => Ok(Some(false)),
        _ => Err(ApiError::bad_request(
            format!("query parameter '{name}' must be 0 or 1"),
            format!("got '{raw}'"),
        )),
    }
}

fn type_name(value: &Value) -> &'static str {
    match value {
        Value::Null => "NoneType",
        Value::Bool(_) => "bool",
        Value::Number(_) => "number",
        Value::String(_) => "str",
        Value::Array(_) => "list",
        Value::Object(_) => "dict",
    }
}

pub fn body_required_str(body: &Body, name: &str) -> ApiResult<String> {
    let Some(value) = body.get(name) else {
        return Err(ApiError::bad_request(
            format!("missing required field: {name}"),
            format!("field '{name}' is required"),
        ));
    };
    if value.is_null() {
        return Err(ApiError::bad_request(
            format!("missing required field: {name}"),
            format!("field '{name}' is required"),
        ));
    }
    let Some(text) = value.as_str() else {
        return Err(ApiError::bad_request(
            format!("field '{name}' must be a string"),
            format!("got {}", type_name(value)),
        ));
    };
    if text.is_empty() {
        return Err(ApiError::bad_request(
            format!("field '{name}' must not be empty"),
            format!("field '{name}' is empty"),
        ));
    }
    Ok(text.to_string())
}

pub fn require_vertebra(body: &Body, name: &str) -> ApiResult<String> {
    let value = body_required_str(body, name)?;
    if !VERTEBRAE.contains(&value.as_str()) {
        return Err(ApiError::bad_request(
            format!("unknown vertebra: '{value}'"),
            format!("available: {}", VERTEBRAE.join(", ")),
        ));
    }
    Ok(value)
}

pub fn body_optional_int(body: &Body, name: &str) -> ApiResult<Option<i64>> {
    let Some(value) = body.get(name) else { return Ok(None) };
    if value.is_null() {
        return Ok(None);
    }
    match value {
        Value::Bool(_) => Err(ApiError::bad_request(
            format!("field '{name}' must be an integer"),
            "got boolean".to_string(),
        )),
        Value::Number(number) => {
            if let Some(i) = number.as_i64() {
                Ok(Some(i))
            } else if let Some(u) = number.as_u64() {
                Ok(Some(u as i64))
            } else if let Some(f) = number.as_f64() {
                if !f.is_finite() || f.fract() != 0.0 {
                    Err(ApiError::bad_request(
                        format!("field '{name}' must be an integer"),
                        format!("got {f:?}"),
                    ))
                } else {
                    Ok(Some(f as i64))
                }
            } else {
                Err(ApiError::bad_request(
                    format!("field '{name}' must be an integer"),
                    format!("got {number}"),
                ))
            }
        }
        Value::String(text) => {
            let trimmed = text.trim();
            if trimmed.is_empty() {
                return Err(ApiError::bad_request(
                    format!("field '{name}' must be an integer"),
                    "got empty string".to_string(),
                ));
            }
            trimmed.parse::<i64>().map(Some).map_err(|_| {
                ApiError::bad_request(
                    format!("field '{name}' must be an integer"),
                    format!("got '{text}'"),
                )
            })
        }
        Value::Array(_) | Value::Object(_) | Value::Null => Err(ApiError::bad_request(
            format!("field '{name}' must be an integer"),
            format!("got {value}"),
        )),
    }
}

pub fn body_optional_str(body: &Body, name: &str, default: Option<&str>) -> ApiResult<Option<String>> {
    let Some(value) = body.get(name) else { return Ok(default.map(str::to_string)) };
    if value.is_null() {
        return Ok(default.map(str::to_string));
    }
    let Some(text) = value.as_str() else {
        return Err(ApiError::bad_request(
            format!("field '{name}' must be a string"),
            format!("got {}", type_name(value)),
        ));
    };
    Ok(Some(text.to_string()))
}

pub fn body_required_int(body: &Body, name: &str) -> ApiResult<i64> {
    match body.get(name) {
        None | Some(Value::Null) => Err(ApiError::bad_request(
            format!("missing required field: {name}"),
            format!("field '{name}' is required"),
        )),
        _ => body_optional_int(body, name)?.ok_or_else(|| {
            ApiError::bad_request(
                format!("missing required field: {name}"),
                format!("field '{name}' is required"),
            )
        }),
    }
}

pub fn body_alias_str(body: &Body, names: &[&str], default: Option<&str>) -> ApiResult<Option<String>> {
    for name in names {
        if let Some(value) = body.get(*name) {
            if value.is_null() {
                continue;
            }
            let Some(text) = value.as_str() else {
                return Err(ApiError::bad_request(
                    format!("field '{name}' must be a string"),
                    format!("got {}", type_name(value)),
                ));
            };
            return Ok(Some(text.to_string()));
        }
    }
    Ok(default.map(str::to_string))
}

pub fn body_bool(body: &Body, name: &str, default: bool) -> ApiResult<bool> {
    let Some(value) = body.get(name) else { return Ok(default) };
    if value.is_null() {
        return Ok(default);
    }
    match value {
        Value::Bool(b) => Ok(*b),
        Value::Number(n) => match n.as_f64() {
            Some(f) if f == 0.0 => Ok(false),
            Some(f) if f == 1.0 => Ok(true),
            _ => Err(ApiError::bad_request(
                format!("field '{name}' must be a boolean"),
                format!("got {value}"),
            )),
        },
        Value::String(text) => match text.trim().to_ascii_lowercase().as_str() {
            "1" | "true" | "yes" | "on" => Ok(true),
            "0" | "false" | "no" | "off" => Ok(false),
            _ => Err(ApiError::bad_request(
                format!("field '{name}' must be a boolean"),
                format!("got {value}"),
            )),
        },
        _ => Err(ApiError::bad_request(
            format!("field '{name}' must be a boolean"),
            format!("got {value}"),
        )),
    }
}

pub fn parse_repeat(value: Option<&Value>, label: &str) -> ApiResult<Option<String>> {
    lumbarlabel_core::store::normalize_repeat_id_json(value, label)
        .map_err(|err| ApiError::bad_request(err.to_string(), err.to_string()))
}

pub fn parse_repeat_query(query: &Query, name: &str) -> ApiResult<Option<String>> {
    let raw = query_value(query, name, false, None)?;
    match raw {
        None => Ok(None),
        Some(value) => lumbarlabel_core::store::normalize_repeat_id_label(
            Some(value.as_str()),
            &format!("query parameter '{name}'"),
        )
        .map_err(|err| ApiError::bad_request(err.to_string(), err.to_string())),
    }
}

pub fn parse_contour(raw: Option<&Value>) -> ApiResult<Vec<[f64; 2]>> {
    let Some(raw) = raw else {
        return Err(ApiError::bad_request(
            "field 'contour' must be a list of [x, y] points",
            "got NoneType",
        ));
    };
    let Some(items) = raw.as_array() else {
        return Err(ApiError::bad_request(
            "field 'contour' must be a list of [x, y] points",
            format!("got {}", type_name(raw)),
        ));
    };
    if items.len() < 3 {
        return Err(ApiError::bad_request(
            "contour must contain at least 3 points",
            format!("got {} point(s)", items.len()),
        ));
    }
    let mut points = Vec::with_capacity(items.len());
    for (index, item) in items.iter().enumerate() {
        let Some(pair) = item.as_array() else {
            return Err(ApiError::bad_request(
                format!("contour[{index}] must be [x, y]"),
                format!("got {item}"),
            ));
        };
        if pair.len() != 2 {
            return Err(ApiError::bad_request(
                format!("contour[{index}] must be [x, y]"),
                format!("got {item}"),
            ));
        }
        let x = number_from_json(&pair[0]).ok_or_else(|| {
            ApiError::bad_request(
                format!("contour[{index}] must contain numeric coordinates"),
                format!("got {item}"),
            )
        })?;
        let y = number_from_json(&pair[1]).ok_or_else(|| {
            ApiError::bad_request(
                format!("contour[{index}] must contain numeric coordinates"),
                format!("got {item}"),
            )
        })?;
        if !x.is_finite() || !y.is_finite() {
            return Err(ApiError::bad_request(
                format!("contour[{index}] coordinates must be finite"),
                format!("got {item}"),
            ));
        }
        points.push([x, y]);
    }
    if geometry::polygon_area(&points) <= 1e-6 {
        return Err(ApiError::bad_request(
            "contour is degenerate (zero area)",
            "contour points must form a non-degenerate polygon",
        ));
    }
    if geometry::is_self_intersecting(&points) {
        return Err(ApiError::bad_request(
            "contour must not self-intersect",
            "reorder contour points to form a simple polygon",
        ));
    }
    Ok(points)
}

fn number_from_json(value: &Value) -> Option<f64> {
    match value {
        Value::Number(n) => n.as_f64(),
        Value::String(s) => s.trim().parse::<f64>().ok(),
        _ => None,
    }
}

pub fn parse_arc_indices(raw: Option<&Value>, point_count: usize) -> ApiResult<[usize; 2]> {
    let Some(raw) = raw else {
        return Err(ApiError::bad_request(
            "field 'arc_indices' must contain exactly two contour vertex indices",
            "got NoneType",
        ));
    };
    let Some(items) = raw.as_array() else {
        return Err(ApiError::bad_request(
            "field 'arc_indices' must contain exactly two contour vertex indices",
            format!("got '{raw}'"),
        ));
    };
    if items.len() != 2 {
        return Err(ApiError::bad_request(
            "field 'arc_indices' must contain exactly two contour vertex indices",
            format!("got {items:?}"),
        ));
    }
    let mut out = [0usize; 2];
    for (pos, value) in items.iter().enumerate() {
        let parsed = match value {
            Value::Number(n) => n.as_i64().or_else(|| n.as_u64().map(|v| v as i64)),
            _ => None,
        };
        let Some(number) = parsed else {
            return Err(ApiError::bad_request(
                format!("arc_indices[{pos}] must be an integer"),
                format!("got {value}"),
            ));
        };
        if number < 0 || number as usize >= point_count {
            return Err(ApiError::bad_request(
                format!(
                    "arc_indices[{pos}] out of range for contour with {point_count} points"
                ),
                format!("got {number}"),
            ));
        }
        out[pos] = number as usize;
    }
    if out[0] == out[1] {
        return Err(ApiError::bad_request(
            "arc_indices must reference two different contour vertices",
            format!("got {out:?}"),
        ));
    }
    Ok(out)
}

pub fn body_anchor(body: &Body) -> ApiResult<Option<[f64; 2]>> {
    let Some(value) = body.get("anchor") else { return Ok(None) };
    if value.is_null() {
        return Ok(None);
    }
    let Some(items) = value.as_array() else {
        return Err(ApiError::bad_request(
            "field 'anchor' must be [x, y]",
            format!("got {value}"),
        ));
    };
    if items.len() != 2 {
        return Err(ApiError::bad_request(
            "field 'anchor' must be [x, y]",
            format!("got {value}"),
        ));
    }
    let x = number_from_json(&items[0]);
    let y = number_from_json(&items[1]);
    match (x, y) {
        (Some(x), Some(y)) if x.is_finite() && y.is_finite() => Ok(Some([x, y])),
        _ => Err(ApiError::bad_request(
            "field 'anchor' must be finite",
            format!("got {value}"),
        )),
    }
}

pub fn content_disposition(filename: &str) -> String {
    if filename.is_ascii() {
        let safe = filename.replace('\\', "\\\\").replace('"', "\\\"");
        return format!("attachment; filename=\"{safe}\"");
    }
    let fallback: String = filename
        .chars()
        .filter(|ch| ch.is_ascii())
        .collect::<String>();
    let fallback = if fallback.is_empty() { "export.zip".to_string() } else { fallback };
    const ENCODE_SET: &percent_encoding::AsciiSet = &percent_encoding::NON_ALPHANUMERIC
        .remove(b'-')
        .remove(b'.')
        .remove(b'_')
        .remove(b'~');
    let quoted: String =
        percent_encoding::utf8_percent_encode(filename, ENCODE_SET).to_string();
    format!("attachment; filename=\"{fallback}\"; filename*=UTF-8''{quoted}")
}

pub fn content_type_for_image(path: &Path) -> String {
    match path
        .extension()
        .and_then(|ext| ext.to_str())
        .map(|ext| ext.to_ascii_lowercase())
        .as_deref()
    {
        Some("jpg") | Some("jpeg") => "image/jpeg".to_string(),
        Some("png") => "image/png".to_string(),
        Some("bmp") => "image/bmp".to_string(),
        Some("webp") => "image/webp".to_string(),
        Some("gif") => "image/gif".to_string(),
        Some("avif") => "image/avif".to_string(),
        Some("tif") | Some("tiff") => "image/tiff".to_string(),
        _ => "application/octet-stream".to_string(),
    }
}

pub fn content_type_for_static(path: &Path) -> String {
    match path
        .extension()
        .and_then(|ext| ext.to_str())
        .map(|ext| ext.to_ascii_lowercase())
        .as_deref()
    {
        Some("html") | Some("htm") => "text/html; charset=utf-8".to_string(),
        Some("js") | Some("mjs") => "text/javascript; charset=utf-8".to_string(),
        Some("css") => "text/css; charset=utf-8".to_string(),
        Some("json") | Some("map") => "application/json; charset=utf-8".to_string(),
        Some("svg") => "image/svg+xml".to_string(),
        Some("txt") => "text/plain; charset=utf-8".to_string(),
        Some("xml") => "text/xml; charset=utf-8".to_string(),
        Some("pdf") => "application/pdf".to_string(),
        Some("webmanifest") => "application/manifest+json".to_string(),
        Some("wasm") => "application/wasm".to_string(),
        Some("ico") => "image/x-icon".to_string(),
        Some("png") => "image/png".to_string(),
        Some("jpg") | Some("jpeg") => "image/jpeg".to_string(),
        Some("webp") => "image/webp".to_string(),
        Some("woff") => "font/woff".to_string(),
        Some("woff2") => "font/woff2".to_string(),
        Some("ttf") => "font/ttf".to_string(),
        _ => "application/octet-stream".to_string(),
    }
}

pub fn file_signature(path: &Path) -> (u128, u64) {
    match std::fs::metadata(path) {
        Ok(meta) => {
            let modified = meta
                .modified()
                .ok()
                .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                .map(|d| d.as_nanos())
                .unwrap_or(0);
            (modified, meta.len())
        }
        Err(_) => (0, 0),
    }
}

pub fn json_number(value: f64) -> Value {
    if value.is_finite() {
        Number::from_f64(value).map(Value::Number).unwrap_or(Value::Null)
    } else {
        Value::Null
    }
}

pub fn map_store_error(err: lumbarlabel_core::store::StoreError) -> ApiError {
    use lumbarlabel_core::store::StoreError;
    let message = err.to_string();
    match err {
        StoreError::InvalidRepeatId(_) => ApiError::bad_request(message.clone(), message),
        StoreError::ExternalModified(_) => ApiError::conflict(
            message.clone(),
            "annotation file changed externally; reload the frame and retry",
        ),
        StoreError::Io(_) | StoreError::Path(_) => {
            ApiError::internal(message.clone(), "internal I/O error")
        }
        StoreError::Json(_) | StoreError::Message(_) => {
            ApiError::internal(message.clone(), message)
        }
    }
}

pub fn map_path_error(err: lumbarlabel_core::paths::PathError) -> ApiError {
    use lumbarlabel_core::paths::PathError;
    let message = err.to_string();
    match err {
        PathError::NotFound(_) => ApiError::not_found(message.clone(), "resource not found"),
        PathError::Invalid(_) | PathError::OutsideRoot(_) => {
            ApiError::bad_request(message.clone(), "invalid request")
        }
    }
}

pub fn map_core_error(err: String) -> ApiError {
    let lower = err.to_lowercase();
    if err.starts_with("no image series found")
        || err.starts_with("frame not found")
        || err.starts_with("subject not found")
    {
        ApiError::not_found(err.clone(), "resource not found")
    } else if err.contains("已被外部修改") || lower.contains("external") {
        ApiError::conflict(
            err.clone(),
            "annotation file changed externally; reload the frame and retry",
        )
    } else if err.starts_with("series not found")
        || err.starts_with("ambiguous frame stem")
        || err.starts_with("invalid ")
        || err.starts_with("unknown ")
    {
        ApiError::bad_request(err.clone(), "invalid request")
    } else if lower.contains("not found") || lower.contains("未找到") || lower.contains("no such file") {
        ApiError::not_found(err.clone(), "resource not found")
    } else {
        ApiError::bad_request(err.clone(), "invalid request")
    }
}

#[derive(Debug, Clone)]
pub struct BinaryResponse {
    pub bytes: Vec<u8>,
    pub content_type: String,
    pub headers: Vec<(String, String)>,
}

impl BinaryResponse {
    pub fn new(bytes: Vec<u8>, content_type: impl Into<String>) -> Self {
        Self {
            bytes,
            content_type: content_type.into(),
            headers: Vec::new(),
        }
    }
    pub fn with_header(mut self, name: impl Into<String>, value: impl Into<String>) -> Self {
        self.headers.push((name.into(), value.into()));
        self
    }
}

fn value_as_f64(value: &Value) -> Option<f64> {
    match value {
        Value::Number(n) => n.as_f64(),
        Value::String(s) => s.trim().parse::<f64>().ok(),
        _ => None,
    }
}

pub fn body_optional_f64(body: &Body, name: &str) -> ApiResult<Option<f64>> {
    let Some(value) = body.get(name) else { return Ok(None) };
    if value.is_null() {
        return Ok(None);
    }
    match value_as_f64(value) {
        Some(number) if number.is_finite() => Ok(Some(number)),
        _ => Err(ApiError::bad_request(
            format!("field '{name}' must be a finite number"),
            format!("got {value}"),
        )),
    }
}

pub fn body_required_f64(body: &Body, name: &str) -> ApiResult<f64> {
    match body.get(name) {
        None | Some(Value::Null) => Err(ApiError::bad_request(
            format!("missing required field: {name}"),
            format!("field '{name}' is required"),
        )),
        _ => body_optional_f64(body, name)?.ok_or_else(|| {
            ApiError::bad_request(
                format!("missing required field: {name}"),
                format!("field '{name}' is required"),
            )
        }),
    }
}

pub fn body_optional_array<'a>(body: &'a Body, name: &str) -> ApiResult<Option<&'a Vec<Value>>> {
    let Some(value) = body.get(name) else { return Ok(None) };
    if value.is_null() {
        return Ok(None);
    }
    match value.as_array() {
        Some(items) => Ok(Some(items)),
        None => Err(ApiError::bad_request(
            format!("field '{name}' must be a list"),
            format!("got {}", type_name(value)),
        )),
    }
}

pub fn body_optional_object<'a>(body: &'a Body, name: &str) -> ApiResult<Option<&'a Map<String, Value>>> {
    let Some(value) = body.get(name) else { return Ok(None) };
    if value.is_null() {
        return Ok(None);
    }
    match value.as_object() {
        Some(items) => Ok(Some(items)),
        None => Err(ApiError::bad_request(
            format!("field '{name}' must be an object"),
            format!("got {}", type_name(value)),
        )),
    }
}


#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn core_error_status_mapping_matches_python() {
        let empty = map_core_error("no image series found in D:\\data\\S".to_string());
        assert_eq!(empty.status, 404);
        let unknown = map_core_error("series not found: nope; available: low_dose".to_string());
        assert_eq!(unknown.status, 400);
        let missing_frame = map_core_error("frame not found in low_dose: f9.jpg".to_string());
        assert_eq!(missing_frame.status, 404);
        let ambiguous = map_core_error("ambiguous frame stem \"a\" in low_dose: [\"a.jpg\", \"a.png\"]".to_string());
        assert_eq!(ambiguous.status, 400);
        let external = map_core_error("标注文件已被外部修改".to_string());
        assert_eq!(external.status, 409);
    }

    #[test]
    fn content_disposition_uses_rfc5987_percent_encoding() {
        let header = content_disposition("患者 A_all.zip");
        assert!(header.contains("filename*=UTF-8''"), "{header}");
        assert!(header.contains("%20A_all.zip"), "{header}");
        assert!(!header.contains('+'), "{header}");
        let ascii = content_disposition("0001_measurements.csv.zip");
        assert_eq!(
            ascii,
            "attachment; filename=\"0001_measurements.csv.zip\""
        );
    }

    #[test]
    fn api_error_empty_detail_falls_back_to_message() {
        let err = ApiError::new(400, "bad input", "");
        assert_eq!(err.detail, "bad input");
    }
}
