//! Minimal MCP stdio JSON-RPC 2.0 server for LumbarLabel.

use std::io::{self, BufRead, BufReader, BufWriter, Write};
use std::path::PathBuf;

use base64::Engine;
use serde_json::{json, Value};

use crate::instructions::INSTRUCTIONS;
use crate::tool_defs::{tool_definitions, tool_names};
use crate::tools::{call_tool, ToolResult};

pub struct Server {
    pub data_root: Option<PathBuf>,
}

impl Server {
    pub fn new(data_root: Option<PathBuf>) -> Self {
        Self { data_root }
    }
}

fn text_content(text: impl Into<String>) -> Value {
    json!({"type": "text", "text": text.into()})
}

fn error_response(id: Value, code: i64, message: impl Into<String>) -> Value {
    json!({
        "jsonrpc": "2.0",
        "id": id,
        "error": {"code": code, "message": message.into()}
    })
}

fn success_response(id: Value, result: Value) -> Value {
    json!({
        "jsonrpc": "2.0",
        "id": id,
        "result": result
    })
}

fn content_from_result(result: ToolResult) -> Result<Vec<Value>, String> {
    match result {
        ToolResult::Json(value) => {
            let text = serde_json::to_string(&value)
                .map_err(|err| format!("无法序列化工具结果: {err}"))?;
            Ok(vec![text_content(text)])
        }
        ToolResult::Text(text) => Ok(vec![text_content(text)]),
        ToolResult::Image { png, meta } => {
            let data = base64::engine::general_purpose::STANDARD.encode(&png);
            let meta_text = serde_json::to_string(&meta)
                .map_err(|err| format!("无法序列化渲染元数据: {err}"))?;
            Ok(vec![
                json!({"type": "image", "data": data, "mimeType": "image/png"}),
                text_content(meta_text),
            ])
        }
    }
}

/// Parse one JSON payload (already framed) and produce a response if one is due.
/// Notifications (`notifications/*` or requests without an `id`) return `None`.
pub fn handle_message(server: &Server, raw: &str) -> Option<Value> {
    let request: Value = match serde_json::from_str(raw) {
        Ok(value) => value,
        Err(err) => {
            return Some(error_response(
                Value::Null,
                -32700,
                format!("Parse error: {err}"),
            ));
        }
    };
    let Some(object) = request.as_object() else {
        return Some(error_response(
            Value::Null,
            -32600,
            "Invalid Request: expected a JSON object",
        ));
    };
    let method_value = object.get("method").and_then(Value::as_str);
    if let Some(method) = method_value {
        if method == "notifications/initialized" || method == "notifications/cancelled" {
            return None;
        }
    }
    let has_id = object.contains_key("id");
    let id = object.get("id").cloned().unwrap_or(Value::Null);
    if !has_id {
        // JSON-RPC notification: execute nothing and emit no response.
        if method_value.is_none() {
            return Some(error_response(
                Value::Null,
                -32600,
                "Invalid Request: missing method",
            ));
        }
        return None;
    }
    if let Some(version) = object.get("jsonrpc") {
        if version.as_str() != Some("2.0") {
            return Some(error_response(
                id,
                -32600,
                "Invalid Request: jsonrpc must be \"2.0\"",
            ));
        }
    }
    let Some(method) = method_value else {
        return Some(error_response(
            id,
            -32600,
            "Invalid Request: missing method",
        ));
    };
    let params = object.get("params").cloned().unwrap_or(Value::Null);
    match method {
        "initialize" => {
            let protocol_version = params
                .get("protocolVersion")
                .and_then(Value::as_str)
                .filter(|text| !text.is_empty())
                .unwrap_or("2024-11-05")
                .to_string();
            let result = json!({
                "protocolVersion": protocol_version,
                "capabilities": {"tools": {"listChanged": false}},
                "serverInfo": {"name": "lumbarlabel", "version": lumbarlabel_core::version()},
                "instructions": INSTRUCTIONS
            });
            Some(success_response(id, result))
        }
        "ping" => Some(success_response(id, json!({}))),
        "tools/list" => {
            let tools: Vec<Value> = tool_definitions();
            Some(success_response(id, json!({"tools": tools})))
        }
        "tools/call" => {
            let Some(params_obj) = params.as_object() else {
                return Some(error_response(
                    id,
                    -32602,
                    "Invalid params: expected an object with name/arguments",
                ));
            };
            let name = match params_obj.get("name") {
                Some(Value::String(name)) => name.clone(),
                _ => {
                    return Some(error_response(
                        id,
                        -32602,
                        "Invalid params: missing tool name",
                    ));
                }
            };
            if !tool_names().contains(&name.as_str()) {
                return Some(error_response(
                    id,
                    -32602,
                    format!("未知工具: {name}"),
                ));
            }
            let arguments = match params_obj.get("arguments") {
                None | Some(Value::Null) => json!({}),
                Some(value) => value.clone(),
            };
            let outcome = call_tool(&name, &arguments, server.data_root.as_deref());
            match outcome {
                Ok(result) => match content_from_result(result) {
                    Ok(content) => Some(success_response(
                        id,
                        json!({"content": content, "isError": false}),
                    )),
                    Err(err) => Some(error_response(id, -32603, err)),
                },
                Err(err) => Some(success_response(
                    id,
                    json!({"content": [text_content(err)], "isError": true}),
                )),
            }
        }
        other => Some(error_response(
            id,
            -32601,
            format!("Method not found: {other}"),
        )),
    }
}

fn read_message<R: BufRead>(reader: &mut R) -> io::Result<Option<String>> {
    loop {
        let mut line = String::new();
        let read = reader.read_line(&mut line)?;
        if read == 0 {
            return Ok(None);
        }
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let lower = trimmed.to_ascii_lowercase();
        if lower.starts_with("content-length:") {
            let length_text = trimmed
                .split_once(':')
                .map(|(_, value)| value.trim())
                .unwrap_or("");
            let length: usize = length_text.parse().map_err(|_| {
                io::Error::new(io::ErrorKind::InvalidData, "invalid Content-Length header")
            })?;
            // Consume remaining headers until the blank line.
            loop {
                let mut header = String::new();
                let header_read = reader.read_line(&mut header)?;
                if header_read == 0 {
                    return Ok(None);
                }
                if header.trim().is_empty() {
                    break;
                }
            }
            let mut buffer = vec![0u8; length];
            reader.read_exact(&mut buffer)?;
            return Ok(Some(String::from_utf8_lossy(&buffer).into_owned()));
        }
        return Ok(Some(line));
    }
}

/// Run the blocking newline-delimited JSON-RPC loop until stdin reaches EOF.
pub fn run_stdio(server: &Server) -> io::Result<()> {
    let stdin = io::stdin();
    let mut reader = BufReader::new(stdin.lock());
    let stdout = io::stdout();
    let mut writer = BufWriter::new(stdout.lock());
    while let Some(raw) = read_message(&mut reader)? {
        if let Some(response) = handle_message(server, &raw) {
            let line = serde_json::to_string(&response)
                .map_err(|err| io::Error::new(io::ErrorKind::Other, err))?;
            writeln!(writer, "{line}")?;
            writer.flush()?;
        }
    }
    Ok(())
}
