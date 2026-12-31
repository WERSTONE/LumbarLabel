//! OpenAI-compatible provider client and connectivity/capability probes.
//!
//! Mirrors ``src/lumbarlabel/core/agent/provider.py`` using async reqwest.
//! Request failures are translated into localized, secret-redacted
//! ``ProviderError`` messages; raw reqwest errors never reach the user.

use std::error::Error as StdError;
use std::fmt;
use std::future::Future;
use std::pin::Pin;
use std::time::Duration;

use base64::Engine as _;
use reqwest::redirect::Policy;
use serde_json::{json, Map, Value};
use tokio_util::sync::CancellationToken;
use url::Url;

use super::config::{
    normalize_base_url, redact_secrets, AgentConfig, ProviderError,
};
use super::tools::tool;
use crate::json_util::{py_int, py_str, py_truthy};

const RETRY_STATUSES: [u16; 5] = [429, 500, 502, 503, 504];
/// Independent TCP/TLS connect timeout so a stalled connection attempt cannot
/// block for the full request timeout.
const CONNECT_TIMEOUT_SECONDS: f64 = 10.0;
/// Short backoff before retrying a connect/request timeout (scaled by
/// `retry_delay_scale` in tests).
const TIMEOUT_RETRY_DELAY_SECONDS: f64 = 0.5;

/// Boxed future returned by the object-safe provider trait.
pub type ChatFuture<'a> = Pin<
    Box<
        dyn Future<Output = Result<(Value, Value), ProviderError>> + Send + 'a,
    >,
>;

/// Async provider interface used by the job manager.
///
/// The default implementation is [`OpenAICompatibleProvider`]; tests and
/// embedders can inject scripted providers through `AgentManager`.
pub trait AgentProvider: Send + Sync {
    fn chat<'a>(
        &'a self,
        messages: Vec<Value>,
        tools: Vec<Value>,
        timeout: f64,
        cancel: CancellationToken,
    ) -> ChatFuture<'a>;
}

// ---------------------------------------------------------------------------
// URL / header helpers
// ---------------------------------------------------------------------------

/// Chat completions URL for a base URL (mirrors Python `_chat_url`).
pub fn chat_url(base_url: &str) -> String {
    let base = base_url.trim_end_matches('/');
    if base.ends_with("/chat/completions") {
        base.to_string()
    } else {
        format!("{base}/chat/completions")
    }
}

/// Models listing URL for a base URL (mirrors Python `_models_url`).
pub fn models_url(base_url: &str) -> String {
    let mut base = base_url.trim_end_matches('/');
    if let Some(stripped) = base.strip_suffix("/chat/completions") {
        base = stripped;
    }
    format!("{base}/models")
}

/// OpenCode Go serves an OpenAI-compatible endpoint but requires the
/// per-conversation `x-opencode-session` routing header on API calls.
pub fn is_opencode_base(base_url: &str) -> bool {
    Url::parse(base_url)
        .ok()
        .and_then(|url| url.host_str().map(str::to_ascii_lowercase))
        .map(|host| host == "opencode.ai" || host.ends_with(".opencode.ai"))
        .unwrap_or(false)
}

/// Safe address representation for connection errors: host:port only, never
/// URL userinfo, path or query.
fn display_address(url: &str) -> String {
    match Url::parse(url) {
        Ok(parsed) => {
            let scheme = parsed.scheme();
            let Some(host) = parsed.host_str() else {
                return sanitize_url_for_message(url);
            };
            let port = parsed
                .port()
                .or_else(|| match scheme {
                    "http" => Some(80),
                    "https" => Some(443),
                    _ => None,
                });
            match port {
                Some(port) => format!("{host}:{port}"),
                None => host.to_string(),
            }
        }
        Err(_) => sanitize_url_for_message(url),
    }
}

fn sanitize_url_for_message(url: &str) -> String {
    // Drop query/fragment and credentials without relying on Url::parse.
    let without_fragment = url.split('#').next().unwrap_or(url);
    let without_query = without_fragment.split('?').next().unwrap_or(url);
    match without_query.split_once("://") {
        Some((scheme, rest)) => {
            let host_part = rest.split('/').next().unwrap_or(rest);
            let host_part = host_part.rsplit('@').next().unwrap_or(host_part);
            format!("{scheme}://{host_part}")
        }
        None => without_query.to_string(),
    }
}

fn timeout_message(address: &str) -> String {
    format!(
        "无法连接模型服务：连接 {address} 超时，\
         请检查模型服务是否已启动、地址和端口是否正确、网络是否可达"
    )
}

fn refused_message(address: &str) -> String {
    format!(
        "无法连接模型服务：{address} 拒绝连接，\
         请检查模型服务是否已启动、地址和端口是否正确、网络是否可达"
    )
}

fn dns_message(address: &str) -> String {
    format!(
        "无法连接模型服务：无法解析地址 {address}，\
         请检查 Base URL 中的主机名、网络和代理设置"
    )
}

fn generic_connect_message(address: &str) -> String {
    format!(
        "无法连接模型服务：无法连接到 {address}，\
         请检查模型服务是否已启动、地址和端口是否正确、网络是否可达"
    )
}

fn find_io_error<'a>(
    error: &'a (dyn StdError + 'static),
) -> Option<&'a std::io::Error> {
    let mut current: Option<&(dyn StdError + 'static)> = Some(error);
    while let Some(err) = current {
        if let Some(io) = err.downcast_ref::<std::io::Error>() {
            return Some(io);
        }
        current = err.source();
    }
    None
}

fn is_timeout_error(error: &reqwest::Error) -> bool {
    let lower = error.to_string().to_ascii_lowercase();
    let io = find_io_error(error);
    let raw_code = io.and_then(|err| err.raw_os_error());
    let kind = io.map(|err| err.kind());
    error.is_timeout()
        || matches!(kind, Some(std::io::ErrorKind::TimedOut))
        || matches!(raw_code, Some(10060) | Some(110))
        || lower.contains("timed out")
}

fn connection_error_message(url: &str, error: &reqwest::Error, api_key: &str) -> String {
    let address = display_address(url);
    let lower = error.to_string().to_ascii_lowercase();
    let io = find_io_error(error);
    let raw_code = io.and_then(|err| err.raw_os_error());
    let kind = io.map(|err| err.kind());
    let is_refused = matches!(kind, Some(std::io::ErrorKind::ConnectionRefused))
        || matches!(raw_code, Some(10061) | Some(111));
    let is_timeout = is_timeout_error(error);
    let looks_dns = lower.contains("dns error")
        || lower.contains("failed to lookup")
        || lower.contains("name or service not known")
        || lower.contains("no addresses found")
        || lower.contains("failed to resolve");
    let message = if is_refused {
        refused_message(&address)
    } else if is_timeout {
        timeout_message(&address)
    } else if looks_dns {
        dns_message(&address)
    } else {
        generic_connect_message(&address)
    };
    redact_secrets(&message, &[api_key])
}

fn connection_provider_error(
    url: &str,
    error: &reqwest::Error,
    api_key: &str,
) -> ProviderError {
    let message = connection_error_message(url, error, api_key);
    if is_timeout_error(error) {
        ProviderError::timeout(message)
    } else {
        ProviderError::new(message)
    }
}

// ---------------------------------------------------------------------------
// cancellation helpers
// ---------------------------------------------------------------------------

fn cancelled_any(
    first: Option<&CancellationToken>,
    second: Option<&CancellationToken>,
) -> bool {
    first.map(|token| token.is_cancelled()).unwrap_or(false)
        || second.map(|token| token.is_cancelled()).unwrap_or(false)
}

async fn wait_cancelled_any(
    first: Option<&CancellationToken>,
    second: Option<&CancellationToken>,
) {
    match (first, second) {
        (Some(a), Some(b)) => {
            tokio::select! {
                _ = a.cancelled() => {}
                _ = b.cancelled() => {}
            }
        }
        (Some(a), None) => a.cancelled().await,
        (None, Some(b)) => b.cancelled().await,
        (None, None) => std::future::pending::<()>().await,
    }
}

async fn wait_retry_delay(
    seconds: f64,
    first: Option<&CancellationToken>,
    second: Option<&CancellationToken>,
) -> bool {
    if cancelled_any(first, second) {
        return true;
    }
    if seconds <= 0.0 {
        return false;
    }
    tokio::select! {
        _ = tokio::time::sleep(Duration::from_secs_f64(seconds)) => false,
        _ = wait_cancelled_any(first, second) => true,
    }
}

// ---------------------------------------------------------------------------
// HTTP JSON helpers
// ---------------------------------------------------------------------------

fn auth_headers(api_key: &str) -> reqwest::header::HeaderMap {
    use reqwest::header::{HeaderMap, HeaderName, HeaderValue, ACCEPT, CONTENT_TYPE};
    let mut headers = HeaderMap::new();
    headers.insert(CONTENT_TYPE, HeaderValue::from_static("application/json"));
    headers.insert(ACCEPT, HeaderValue::from_static("application/json"));
    if !api_key.is_empty() {
        if let Ok(mut value) = HeaderValue::from_str(&format!("Bearer {api_key}")) {
            value.set_sensitive(true);
            headers.insert(HeaderName::from_static("authorization"), value);
        }
    }
    headers
}

fn detail_from_error_body(raw: &[u8]) -> String {
    let body = String::from_utf8_lossy(raw).into_owned();
    let mut detail = String::new();
    if let Ok(parsed) = serde_json::from_str::<Value>(&body) {
        if let Some(map) = parsed.as_object() {
            if let Some(err) = map.get("error") {
                match err {
                    Value::Object(inner) => {
                        let message = inner.get("message").filter(|value| py_truthy(value));
                        let code = inner.get("code").filter(|value| py_truthy(value));
                        detail = match message {
                            Some(value) => py_str(value),
                            None => match code {
                                Some(value) => py_str(value),
                                None => String::new(),
                            },
                        };
                    }
                    other if py_truthy(other) => detail = py_str(other),
                    _ => {}
                }
            }
            if detail.is_empty() {
                if let Some(message) = map.get("message") {
                    detail = py_str(message);
                }
            }
        } else {
            detail = body.clone();
        }
    } else {
        detail = body;
    }
    let collapsed = detail.trim().replace('\n', " ");
    collapsed.chars().take(400).collect()
}

fn status_message(status: u16, api_key: &str, detail: &str) -> String {
    let mut message = if status == 401 || status == 403 {
        if api_key.is_empty() {
            "模型服务要求认证，但当前未填写 API Key".to_string()
        } else {
            "模型服务认证失败，请检查 API Key".to_string()
        }
    } else if status == 404 {
        "模型服务返回 404，请检查 Base URL 与模型名称".to_string()
    } else if status == 429 {
        "模型服务请求过于频繁或额度不足".to_string()
    } else {
        format!("模型服务返回 HTTP {status}")
    };
    if !detail.is_empty() {
        message.push('：');
        message.push_str(detail);
    }
    redact_secrets(&message, &[api_key])
}

async fn http_json(
    url: &str,
    payload: Option<&Value>,
    api_key: &str,
    timeout: f64,
    method: Option<&str>,
    cancel: Option<&CancellationToken>,
    session_id: Option<&str>,
) -> Result<Value, ProviderError> {
    if cancelled_any(cancel, None) {
        return Err(ProviderError::new("已取消"));
    }
    let timeout_f = timeout.max(0.05);
    let method_name = method.unwrap_or(if payload.is_some() { "POST" } else { "GET" });
    let client = reqwest::Client::builder()
        .redirect(Policy::limited(5))
        .connect_timeout(Duration::from_secs_f64(CONNECT_TIMEOUT_SECONDS))
        .timeout(Duration::from_secs_f64(timeout_f))
        .build()
        .map_err(|_| ProviderError::new("无法初始化模型服务连接"))?;
    let mut headers = auth_headers(api_key);
    if let Some(session_id) = session_id.filter(|value| !value.is_empty()) {
        if let Ok(value) = reqwest::header::HeaderValue::from_str(session_id) {
            headers.insert(
                reqwest::header::HeaderName::from_static("x-opencode-session"),
                value,
            );
        }
    }
    let mut request = client
        .request(
            reqwest::Method::from_bytes(method_name.as_bytes())
                .map_err(|_| ProviderError::new("模型服务请求方法无效"))?,
            url,
        )
        .headers(headers);
    if let Some(payload) = payload {
        let body = serde_json::to_vec(payload)
            .map_err(|_| ProviderError::new("无法序列化模型请求"))?;
        request = request.body(body);
    }
    let mut response = tokio::select! {
        biased;
        _ = wait_cancelled_any(cancel, None) => {
            return Err(ProviderError::new("已取消"));
        }
        result = request.send() => {
            match result {
                Ok(response) => response,
                Err(error) => {
                    if cancelled_any(cancel, None) {
                        return Err(ProviderError::new("已取消"));
                    }
                    return Err(connection_provider_error(url, &error, api_key));
                }
            }
        }
    };
    let status = response.status().as_u16();
    if !(200..300).contains(&status) {
        // Only read up to 4096 bytes from an error response (matching Python's
        // `response.read(4096)`), so a hostile endpoint cannot force the
        // sidecar to buffer an unbounded error body.
        let mut limited = Vec::with_capacity(4096);
        while limited.len() < 4096 {
            let next = tokio::select! {
                biased;
                _ = wait_cancelled_any(cancel, None) => {
                    return Err(ProviderError::new("已取消"));
                }
                result = response.chunk() => match result {
                    Ok(chunk) => chunk,
                    Err(error) => {
                        if cancelled_any(cancel, None) {
                            return Err(ProviderError::new("已取消"));
                        }
                        return Err(connection_provider_error(url, &error, api_key));
                    }
                }
            };
            let Some(chunk) = next else { break };
            let remaining = 4096 - limited.len();
            let take = remaining.min(chunk.len());
            limited.extend_from_slice(&chunk[..take]);
            if take < chunk.len() {
                break;
            }
        }
        if cancelled_any(cancel, None) {
            return Err(ProviderError::new("已取消"));
        }
        let detail = detail_from_error_body(&limited);
        return Err(ProviderError::with_status(
            status_message(status, api_key, &detail),
            Some(status),
        ));
    }
    let raw = tokio::select! {
        biased;
        _ = wait_cancelled_any(cancel, None) => {
            return Err(ProviderError::new("已取消"));
        }
        result = response.bytes() => {
            match result {
                Ok(bytes) => bytes,
                Err(error) => {
                    if cancelled_any(cancel, None) {
                        return Err(ProviderError::new("已取消"));
                    }
                    return Err(connection_provider_error(url, &error, api_key));
                }
            }
        }
    };
    if cancelled_any(cancel, None) {
        return Err(ProviderError::new("已取消"));
    }
    let parsed = serde_json::from_slice::<Value>(&raw)
        .map_err(|_| ProviderError::new("模型服务返回了无效 JSON"))?;
    if !parsed.is_object() {
        return Err(ProviderError::new("模型服务返回格式不正确"));
    }
    Ok(parsed)
}

// ---------------------------------------------------------------------------
// Message normalization
// ---------------------------------------------------------------------------

fn py_truthy_or<'a>(value: Option<&'a Value>, fallback: &'a str) -> String {
    match value {
        Some(item) if py_truthy(item) => py_str(item),
        _ => fallback.to_string(),
    }
}

/// Normalize an OpenAI assistant message to the compact shape used by the
/// conversation loop (mirrors Python `_normalize_message`).
pub fn normalize_message(message: &Value) -> Value {
    let map = message.as_object();
    let role = map
        .map(|inner| py_truthy_or(inner.get("role"), "assistant"))
        .unwrap_or_else(|| "assistant".to_string());
    let raw_content = map.and_then(|inner| inner.get("content"));
    let content = match raw_content {
        None | Some(Value::Null) => Value::Null,
        Some(Value::Array(parts)) => {
            let mut pieces: Vec<String> = Vec::new();
            for part in parts {
                match part {
                    Value::Object(inner) if inner.get("type").and_then(Value::as_str) == Some("text") => {
                        let text = match inner.get("text") {
                            Some(value) if py_truthy(value) => py_str(value),
                            _ => String::new(),
                        };
                        pieces.push(text);
                    }
                    Value::String(text) => pieces.push(text.clone()),
                    _ => {}
                }
            }
            Value::String(
                pieces
                    .into_iter()
                    .filter(|piece| !piece.is_empty())
                    .collect::<Vec<_>>()
                    .join("\n"),
            )
        }
        Some(Value::String(text)) => Value::String(text.clone()),
        Some(other) => Value::String(py_str(other)),
    };
    let mut normalized = Map::new();
    normalized.insert("role".to_string(), Value::String(role));
    normalized.insert("content".to_string(), content);
    if let Some(Value::Array(raw_calls)) = map.and_then(|inner| inner.get("tool_calls")) {
        if !raw_calls.is_empty() {
            let mut calls = Vec::new();
            for (index, call) in raw_calls.iter().enumerate() {
                let Some(call_map) = call.as_object() else {
                    continue;
                };
                let function_map = call_map
                    .get("function")
                    .and_then(Value::as_object);
                let name = match function_map.and_then(|inner| inner.get("name")) {
                    Some(value) if py_truthy(value) => py_str(value),
                    _ => py_truthy_or(call_map.get("name"), ""),
                };
                let raw_args = function_map
                    .and_then(|inner| inner.get("arguments"))
                    .or_else(|| call_map.get("arguments"))
                    .cloned()
                    .unwrap_or_else(|| Value::String("{}".to_string()));
                let args = match raw_args {
                    Value::String(text) => text,
                    other => serde_json::to_string(&other).unwrap_or_else(|_| "{}".to_string()),
                };
                let id = match call_map.get("id") {
                    Some(value) if py_truthy(value) => py_str(value),
                    _ => format!("call_{index}"),
                };
                let mut function = Map::new();
                function.insert("name".to_string(), Value::String(name));
                function.insert("arguments".to_string(), Value::String(args));
                let mut entry = Map::new();
                entry.insert("id".to_string(), Value::String(id));
                entry.insert("type".to_string(), Value::String("function".to_string()));
                entry.insert("function".to_string(), Value::Object(function));
                calls.push(Value::Object(entry));
            }
            if !calls.is_empty() {
                normalized.insert("tool_calls".to_string(), Value::Array(calls));
            }
        }
    }
    Value::Object(normalized)
}

fn usage_int(usage: &Map<String, Value>, key: &str) -> i64 {
    match usage.get(key) {
        Some(value) if py_truthy(value) => py_int(value).unwrap_or(0),
        _ => 0,
    }
}

fn value_char_count(value: &Value) -> usize {
    match value {
        Value::Null => 0,
        Value::String(text) => text.chars().count(),
        Value::Array(items) => items.iter().map(value_char_count).sum(),
        other if py_truthy(other) => py_str(other).chars().count(),
        _ => 0,
    }
}

/// Character count of provider reasoning fields, without retaining the text.
fn reasoning_chars_from_message(message: &Map<String, Value>) -> usize {
    for key in ["reasoning_content", "reasoning"] {
        if let Some(value) = message.get(key) {
            let count = value_char_count(value);
            if count > 0 {
                return count;
            }
        }
    }
    0
}

// ---------------------------------------------------------------------------
// Provider implementation
// ---------------------------------------------------------------------------

pub struct OpenAICompatibleProvider {
    pub config: AgentConfig,
    cancel: Option<CancellationToken>,
    retry_delay_scale: f64,
    opencode_session_id: Option<String>,
}

impl fmt::Debug for OpenAICompatibleProvider {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("OpenAICompatibleProvider")
            .field("base_url", &self.config.base_url)
            .field("model", &self.config.model)
            .field("has_api_key", &!self.config.api_key.is_empty())
            .field("has_cancel", &self.cancel.is_some())
            .finish()
    }
}

impl OpenAICompatibleProvider {
    fn session_id_for(base_url: &str) -> Option<String> {
        if is_opencode_base(base_url) {
            Some(uuid::Uuid::new_v4().to_string())
        } else {
            None
        }
    }

    pub fn new(config: AgentConfig) -> Self {
        let opencode_session_id = Self::session_id_for(&config.base_url);
        Self {
            config,
            cancel: None,
            retry_delay_scale: 1.0,
            opencode_session_id,
        }
    }

    pub fn with_cancel(config: AgentConfig, cancel: CancellationToken) -> Self {
        let opencode_session_id = Self::session_id_for(&config.base_url);
        Self {
            config,
            cancel: Some(cancel),
            retry_delay_scale: 1.0,
            opencode_session_id,
        }
    }

    /// Scale retry backoff delays (production is 1.0 => 2s/4s). Useful for
    /// deterministic local tests without waits.
    pub fn with_retry_delay_scale(mut self, scale: f64) -> Self {
        self.retry_delay_scale = scale.max(0.0);
        self
    }

    /// Send a chat completion request using the provider's stored cancel token
    /// (if any).
    pub async fn chat(
        &self,
        messages: &[Value],
        tools: &[Value],
        timeout: f64,
    ) -> Result<(Value, Value), ProviderError> {
        self.run_chat(messages, tools, timeout, None).await
    }

    async fn run_chat(
        &self,
        messages: &[Value],
        tools: &[Value],
        timeout: f64,
        extra_cancel: Option<&CancellationToken>,
    ) -> Result<(Value, Value), ProviderError> {
        let stored = self.cancel.as_ref();
        let cancel_first = stored;
        let cancel_second = extra_cancel;
        let payload = json!({
            "model": self.config.model,
            "messages": messages,
            "tools": tools,
            "tool_choice": "auto",
        });
        let url = chat_url(&self.config.base_url);
        let mut status_retries = 0u32;
        let mut timeout_retries = 0u32;
        let response = loop {
            if cancelled_any(cancel_first, cancel_second) {
                return Err(ProviderError::new("已取消"));
            }
            let request_cancel = match (cancel_first, cancel_second) {
                (Some(a), Some(_)) => Some(a),
                (Some(a), None) => Some(a),
                (None, Some(b)) => Some(b),
                (None, None) => None,
            };
            // When both tokens are present both must be observable during the
            // HTTP wait. `http_json` accepts one token, so use a linked child
            // only when the second differs from the first.
            let linked;
            let effective_cancel = match (cancel_first, cancel_second) {
                (Some(a), Some(b)) => {
                    linked = CancellationToken::new();
                    if a.is_cancelled() || b.is_cancelled() {
                        linked.cancel();
                    } else {
                        let linked = linked.clone();
                        let a = a.clone();
                        let b = b.clone();
                        tokio::spawn(async move {
                            tokio::select! {
                                _ = a.cancelled() => linked.cancel(),
                                _ = b.cancelled() => linked.cancel(),
                            }
                        });
                    }
                    Some(&linked)
                }
                _ => request_cancel,
            };
            let result = http_json(
                &url,
                Some(&payload),
                &self.config.api_key,
                timeout,
                None,
                effective_cancel,
                self.opencode_session_id.as_deref(),
            )
            .await;
            match result {
                Ok(value) => break value,
                Err(exc) => {
                    if cancelled_any(cancel_first, cancel_second) {
                        return Err(ProviderError::new("已取消"));
                    }
                    // Keep the existing 429/5xx retry policy (up to two
                    // retries), and add at most one short retry for
                    // connect/request timeouts. Deterministic failures
                    // (401/403/404/400, refused connection, DNS, invalid
                    // payloads) are never retried.
                    let retryable_status = exc
                        .status
                        .map(|status| RETRY_STATUSES.contains(&status))
                        .unwrap_or(false);
                    let do_status_retry = retryable_status && status_retries < 2;
                    let do_timeout_retry = exc.timed_out && timeout_retries < 1;
                    if do_status_retry || do_timeout_retry {
                        let delay = if do_status_retry {
                            status_retries += 1;
                            2.0
                                * (status_retries as f64)
                                * self.retry_delay_scale
                        } else {
                            timeout_retries += 1;
                            TIMEOUT_RETRY_DELAY_SECONDS * self.retry_delay_scale
                        };
                        if wait_retry_delay(
                            delay.max(0.0),
                            cancel_first,
                            cancel_second,
                        )
                        .await
                        {
                            return Err(ProviderError::new("已取消"));
                        }
                        continue;
                    }
                    return Err(exc);
                }
            }
        };
        let choices = response
            .get("choices")
            .and_then(Value::as_array)
            .filter(|items| !items.is_empty())
            .ok_or_else(|| ProviderError::new("模型服务未返回 choices"))?;
        let choice = choices[0].as_object();
        let message = choice
            .and_then(|inner| inner.get("message"))
            .and_then(Value::as_object)
            .ok_or_else(|| ProviderError::new("模型服务返回了无效消息"))?;
        let finish_reason = choice
            .and_then(|inner| inner.get("finish_reason"))
            .filter(|value| py_truthy(value))
            .cloned();
        let reasoning_chars = reasoning_chars_from_message(message);
        let empty_usage = Map::new();
        let raw_usage = response
            .get("usage")
            .and_then(Value::as_object)
            .unwrap_or(&empty_usage);
        let usage = json!({
            "prompt_tokens": usage_int(raw_usage, "prompt_tokens"),
            "completion_tokens": usage_int(raw_usage, "completion_tokens"),
            "total_tokens": usage_int(raw_usage, "total_tokens"),
        });
        let mut normalized = normalize_message(&Value::Object(message.clone()));
        if finish_reason.is_some() || reasoning_chars > 0 {
            if let Some(map) = normalized.as_object_mut() {
                map.insert(
                    "_meta".to_string(),
                    json!({
                        "finish_reason": finish_reason.unwrap_or(Value::Null),
                        "reasoning_chars": reasoning_chars,
                    }),
                );
            }
        }
        Ok((normalized, usage))
    }
}

impl AgentProvider for OpenAICompatibleProvider {
    fn chat<'a>(
        &'a self,
        messages: Vec<Value>,
        tools: Vec<Value>,
        timeout: f64,
        cancel: CancellationToken,
    ) -> ChatFuture<'a> {
        Box::pin(async move {
            self.run_chat(&messages, &tools, timeout, Some(&cancel))
                .await
        })
    }
}

// ---------------------------------------------------------------------------
// Capability and connectivity probes
// ---------------------------------------------------------------------------

fn test_image_data_url() -> String {
    // 96x96 white RGB PNG with a red ellipse centered at (48, 48), radius 20.
    let width = 96u32;
    let height = 96u32;
    let mut image = image::RgbImage::new(width, height);
    for (x, y, pixel) in image.enumerate_pixels_mut() {
        let dx = x as f64 - 48.0;
        let dy = y as f64 - 48.0;
        *pixel = if dx * dx + dy * dy <= 20.0 * 20.0 {
            image::Rgb([255, 0, 0])
        } else {
            image::Rgb([255, 255, 255])
        };
    }
    let mut png = Vec::new();
    let encoder = image::codecs::png::PngEncoder::new(&mut png);
    image::ImageEncoder::write_image(
        encoder,
        image.as_raw(),
        width,
        height,
        image::ExtendedColorType::Rgb8,
    )
    .expect("encode capability test image");
    let encoded = base64::engine::general_purpose::STANDARD.encode(&png);
    format!("data:image/png;base64,{encoded}")
}

/// Probe whether the configured model accepts image input and calls tools.
pub async fn test_vision_tool_calling(config: &AgentConfig) -> Value {
    let data_url = test_image_data_url();
    let tools = vec![tool(
        "report_shape_color",
        "Report the color of the observed shape.",
        Some(json!({"color": {"type": "string", "enum": ["red", "green", "blue"]}})),
        Some(&["color"]),
    )];
    let messages = vec![
        json!({
            "role": "system",
            "content": "You are validating image input and tool calling. You MUST call report_shape_color with the observed color.",
        }),
        json!({
            "role": "user",
            "content": [
                {
                    "type": "text",
                    "text": "What color is the shape? Call report_shape_color once.",
                },
                {
                    "type": "image_url",
                    "image_url": {"url": data_url, "detail": "low"},
                },
            ],
        }),
    ];
    let timeout = config.timeout_s.clamp(10, 45) as f64;
    let provider = OpenAICompatibleProvider::new(config.clone());
    let response = match provider.chat(&messages, &tools, timeout).await {
        Ok((message, _usage)) => message,
        Err(exc) => {
            let message = redact_secrets(&exc.message, &[config.api_key.as_str()]);
            return json!({
                "ok": false,
                "tool_calling": false,
                "vision": false,
                "error": message,
                "message": message,
            });
        }
    };
    let mut tool_calling = false;
    let mut color: Option<String> = None;
    if let Some(calls) = response.get("tool_calls").and_then(Value::as_array) {
        for call in calls {
            let Some(call_map) = call.as_object() else {
                continue;
            };
            let function = call_map.get("function").and_then(Value::as_object);
            let name = match function.and_then(|inner| inner.get("name")) {
                Some(value) if py_truthy(value) => py_str(value),
                _ => match call_map.get("name") {
                    Some(value) if py_truthy(value) => py_str(value),
                    _ => String::new(),
                },
            };
            if name != "report_shape_color" {
                continue;
            }
            tool_calling = true;
            let raw_args = function
                .and_then(|inner| inner.get("arguments"))
                .or_else(|| call_map.get("arguments"))
                .cloned()
                .unwrap_or_else(|| Value::String("{}".to_string()));
            let args_value = match raw_args {
                Value::String(text) => {
                    serde_json::from_str::<Value>(&text).unwrap_or_else(|_| json!({}))
                }
                other => other,
            };
            if let Some(args) = args_value.as_object() {
                if let Some(Value::String(value)) = args.get("color") {
                    color = Some(value.clone());
                }
            }
            break;
        }
    }
    let vision = color.as_deref() == Some("red");
    let ok = tool_calling && vision;
    let message = if ok {
        "图像输入与工具调用正常"
    } else if !tool_calling {
        "模型未调用工具，可能不支持 tool calling 或图像输入"
    } else {
        "模型调用了工具，但未能正确识别测试图像颜色"
    };
    json!({
        "ok": ok,
        "tool_calling": tool_calling,
        "vision": vision,
        "detected_color": color,
        "message": message,
    })
}

fn trim_nonempty_str(value: Option<&Value>) -> Option<String> {
    match value {
        Some(Value::String(text)) if !text.trim().is_empty() => {
            Some(text.trim().to_string())
        }
        _ => None,
    }
}

/// Test connectivity and model availability against the configured (or
/// overridden) OpenAI-compatible endpoint.
pub async fn test_provider_connection(
    config: &AgentConfig,
    overrides: Option<&Value>,
) -> Value {
    let overrides_map = overrides.and_then(Value::as_object);
    let raw_base = overrides_map.and_then(|map| map.get("base_url"));
    let mut base_url = config.base_url.clone();
    let mut base_url_changed = false;
    if let Some(raw) = raw_base {
        if let Some(text) = raw.as_str().map(str::trim).filter(|text| !text.is_empty()) {
            match normalize_base_url(text) {
                Ok(normalized) => {
                    base_url_changed = normalized
                        != config.base_url.trim().trim_end_matches('/');
                    base_url = normalized;
                }
                Err(err) => return json!({"ok": false, "error": err}),
            }
        }
    }
    let raw_key = overrides_map
        .and_then(|map| map.get("api_key"))
        .and_then(Value::as_str)
        .map(str::to_string);
    let has_override_key = raw_key
        .as_deref()
        .map(|text| !text.trim().is_empty())
        .unwrap_or(false);
    let api_key = if has_override_key {
        raw_key.as_deref().unwrap_or("").trim().to_string()
    } else if base_url_changed {
        String::new()
    } else {
        config.api_key.clone()
    };
    let model = overrides_map
        .and_then(|map| map.get("model"))
        .and_then(|value| trim_nonempty_str(Some(value)))
        .unwrap_or_else(|| config.model.clone());
    let url = models_url(&base_url);
    let session_id = if is_opencode_base(&base_url) {
        Some(uuid::Uuid::new_v4().to_string())
    } else {
        None
    };
    let data = match http_json(
        &url,
        None,
        &api_key,
        15.0,
        Some("GET"),
        None,
        session_id.as_deref(),
    )
    .await
    {
        Ok(value) => value,
        Err(exc) => {
            let raw_key_str = raw_key.as_deref().unwrap_or("");
            let message = redact_secrets(
                &exc.message,
                &[config.api_key.as_str(), raw_key_str],
            );
            return json!({"ok": false, "error": message});
        }
    };
    let mut ids: Vec<String> = Vec::new();
    let raw_list = data
        .get("data")
        .and_then(Value::as_array)
        .or_else(|| data.get("models").and_then(Value::as_array));
    if let Some(items) = raw_list {
        for item in items {
            match item {
                Value::Object(map) => {
                    if let Some(id) = map.get("id") {
                        if py_truthy(id) {
                            ids.push(py_str(id));
                        }
                    }
                }
                Value::String(text) => ids.push(text.clone()),
                _ => {}
            }
            if ids.len() >= 50 {
                break;
            }
        }
    }
    let model_available: Option<bool> = if !model.is_empty() && !ids.is_empty() {
        Some(ids.iter().any(|item| item == &model))
    } else {
        None
    };
    let models: Vec<Value> = ids
        .iter()
        .take(20)
        .map(|item| Value::String(item.clone()))
        .collect();
    let message = if !model.is_empty() && model_available == Some(false) {
        "连接成功，但未在模型列表中看到该模型"
    } else {
        "连接成功"
    };
    json!({
        "ok": true,
        "models": models,
        "model_available": model_available,
        "message": message,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    fn test_config(base_url: &str) -> AgentConfig {
        AgentConfig {
            enabled: true,
            provider: "openai_compatible".to_string(),
            base_url: base_url.to_string(),
            model: "mock-model".to_string(),
            api_key: "sk-test-secret".to_string(),
            api_key_source: "file".to_string(),
            max_steps: 12,
            timeout_s: 30,
        }
    }

    #[derive(Debug)]
    struct RecordedRequest {
        method: String,
        path: String,
        headers: String,
        body: String,
    }

    async fn read_request(
        stream: &mut tokio::net::TcpStream,
    ) -> Option<RecordedRequest> {
        let mut buffer = Vec::new();
        let mut chunk = [0u8; 4096];
        let header_end;
        loop {
            let n = stream.read(&mut chunk).await.ok()?;
            if n == 0 {
                return None;
            }
            buffer.extend_from_slice(&chunk[..n]);
            if let Some(pos) = buffer
                .windows(4)
                .position(|window| window == b"\r\n\r\n")
            {
                header_end = pos + 4;
                break;
            }
        }
        let header_text = String::from_utf8_lossy(&buffer[..header_end]).into_owned();
        let content_length = header_text
            .lines()
            .find_map(|line| {
                let (key, value) = line.split_once(':')?;
                if key.eq_ignore_ascii_case("content-length") {
                    value.trim().parse::<usize>().ok()
                } else {
                    None
                }
            })
            .unwrap_or(0);
        while buffer.len() < header_end + content_length {
            let n = stream.read(&mut chunk).await.ok()?;
            if n == 0 {
                break;
            }
            buffer.extend_from_slice(&chunk[..n]);
        }
        let body = String::from_utf8_lossy(&buffer[header_end..]).into_owned();
        let mut lines = header_text.lines();
        let request_line = lines.next().unwrap_or("");
        let mut parts = request_line.split_whitespace();
        let method = parts.next().unwrap_or("").to_string();
        let path = parts.next().unwrap_or("").to_string();
        let headers = header_text.to_ascii_lowercase();
        Some(RecordedRequest {
            method,
            path,
            headers,
            body,
        })
    }

    async fn respond(
        stream: &mut tokio::net::TcpStream,
        status: u16,
        body: &str,
    ) {
        let reason = match status {
            200 => "OK",
            401 => "Unauthorized",
            404 => "Not Found",
            429 => "Too Many Requests",
            500 => "Internal Server Error",
            502 => "Bad Gateway",
            _ => "Status",
        };
        let response = format!(
            "HTTP/1.1 {status} {reason}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        );
        let _ = stream.write_all(response.as_bytes()).await;
        let _ = stream.shutdown().await;
    }

    #[test]
    fn urls_and_headers_match_python_rules() {
        assert_eq!(
            chat_url("https://example.com/v1/"),
            "https://example.com/v1/chat/completions"
        );
        assert_eq!(
            chat_url("https://example.com/v1/chat/completions"),
            "https://example.com/v1/chat/completions"
        );
        let headers = auth_headers("sk-secret");
        assert_eq!(headers["content-type"], "application/json");
        assert_eq!(headers["accept"], "application/json");
        assert_eq!(headers["authorization"], "Bearer sk-secret");
        assert!(headers["authorization"].is_sensitive());
        assert!(auth_headers("").get("authorization").is_none());
        assert_eq!(
            models_url("https://example.com/v1/"),
            "https://example.com/v1/models"
        );
        assert_eq!(
            models_url("https://example.com/v1/chat/completions"),
            "https://example.com/v1/models"
        );
        assert_eq!(display_address("http://127.0.0.1:1234/v1?x=1"), "127.0.0.1:1234");
        assert_eq!(display_address("https://example.com/v1"), "example.com:443");
    }

    #[test]
    fn normalize_message_handles_content_lists_and_tool_calls() {
        let normalized = normalize_message(&json!({
            "role": "assistant",
            "content": [
                {"type": "text", "text": "hello"},
                {"type": "image_url", "image_url": {"url": "data:x"}},
                {"type": "text", "text": ""},
                "world"
            ],
            "tool_calls": [
                {
                    "id": "a",
                    "function": {"name": "save_draft", "arguments": {"vertebra": "L1"}}
                },
                {
                    "function": {"name": "mark_missing", "arguments": "{\"vertebra\":\"L2\"}"}
                },
                "bad"
            ],
        }));
        assert_eq!(normalized["role"], "assistant");
        assert_eq!(normalized["content"], "hello\nworld");
        let calls = normalized["tool_calls"].as_array().unwrap();
        assert_eq!(calls.len(), 2);
        assert_eq!(calls[0]["id"], "a");
        assert_eq!(calls[0]["function"]["name"], "save_draft");
        assert_eq!(calls[0]["function"]["arguments"], "{\"vertebra\":\"L1\"}");
        assert_eq!(calls[1]["id"], "call_1");

        let plain = normalize_message(&json!({"content": "hi"}));
        assert_eq!(plain["role"], "assistant");
        assert_eq!(plain["content"], "hi");
        assert!(plain.get("tool_calls").is_none());
        let numeric = normalize_message(&json!({"role": "assistant", "content": 7}));
        assert_eq!(numeric["content"], "7");
        let empty = normalize_message(&json!({"role": "assistant", "content": null}));
        assert_eq!(empty["content"], Value::Null);
    }

    #[tokio::test]
    async fn chat_success_parses_message_usage_and_sends_auth() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let captured = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let captured_clone = captured.clone();
        let server = tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.unwrap();
            let request = read_request(&mut stream).await.unwrap();
            captured_clone.lock().unwrap().push(request);
            let body = json!({
                "choices": [{
                    "message": {
                        "role": "assistant",
                        "content": null,
                        "tool_calls": [{
                            "id": "call_1",
                            "type": "function",
                            "function": {
                                "name": "save_draft",
                                "arguments": "{\"vertebra\":\"L1\"}"
                            }
                        }]
                    }
                }],
                "usage": {"prompt_tokens": 11, "completion_tokens": 7, "total_tokens": 18}
            })
            .to_string();
            respond(&mut stream, 200, &body).await;
        });
        let config = test_config(&format!("http://{addr}/v1"));
        let provider = OpenAICompatibleProvider::new(config);
        let messages = vec![json!({"role": "user", "content": "hello"})];
        let tools = vec![json!({"type": "function", "function": {"name": "x"}})];
        let (message, usage) = provider.chat(&messages, &tools, 5.0).await.unwrap();
        server.await.unwrap();
        assert_eq!(message["role"], "assistant");
        assert_eq!(message["tool_calls"][0]["function"]["name"], "save_draft");
        assert_eq!(usage["prompt_tokens"], 11);
        assert_eq!(usage["completion_tokens"], 7);
        assert_eq!(usage["total_tokens"], 18);

        let requests = captured.lock().unwrap();
        let request = &requests[0];
        assert_eq!(request.method, "POST");
        assert_eq!(request.path, "/v1/chat/completions");
        assert!(request.headers.contains("authorization: bearer sk-test-secret"));
        let body: Value = serde_json::from_str(&request.body).unwrap();
        assert_eq!(body["model"], "mock-model");
        assert_eq!(body["tool_choice"], "auto");
        assert_eq!(body["messages"][0]["content"], "hello");
        assert_eq!(body["tools"].as_array().unwrap().len(), 1);
    }

    #[tokio::test]
    async fn chat_retries_retryable_statuses_and_succeeds() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let calls = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let calls_clone = calls.clone();
        let server = tokio::spawn(async move {
            for attempt in 0..2 {
                let (mut stream, _) = listener.accept().await.unwrap();
                let _ = read_request(&mut stream).await.unwrap();
                calls_clone.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                if attempt == 0 {
                    respond(&mut stream, 502, "{\"error\":{\"message\":\"upstream\"}}").await;
                } else {
                    respond(
                        &mut stream,
                        200,
                        "{\"choices\":[{\"message\":{\"role\":\"assistant\",\"content\":\"ok\"}}]}",
                    )
                    .await;
                }
            }
        });
        let config = test_config(&format!("http://{addr}/v1"));
        let provider = OpenAICompatibleProvider::new(config).with_retry_delay_scale(0.001);
        let result = provider.chat(&[], &[], 5.0).await.unwrap();
        server.await.unwrap();
        assert_eq!(calls.load(std::sync::atomic::Ordering::SeqCst), 2);
        assert_eq!(result.0["content"], "ok");
        assert_eq!(result.1["total_tokens"], 0);
    }

    #[tokio::test]
    async fn non_retryable_http_errors_are_localized_and_redacted() {
        let secret = "sk-very-secret-audit-key";
        for (status, expected) in [
            (401, "模型服务认证失败，请检查 API Key"),
            (404, "模型服务返回 404，请检查 Base URL 与模型名称"),
            (429, "模型服务请求过于频繁或额度不足"),
            (400, "模型服务返回 HTTP 400"),
        ] {
            let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let addr = listener.local_addr().unwrap();
            let body = format!(
                "{{\"error\":{{\"message\":\"invalid key {secret} Authorization: Bearer {secret}\"}}}}"
            );
            let attempts = if status == 429 { 3 } else { 1 };
            let server = tokio::spawn(async move {
                for _ in 0..attempts {
                    let (mut stream, _) = listener.accept().await.unwrap();
                    let _ = read_request(&mut stream).await.unwrap();
                    respond(&mut stream, status, &body).await;
                }
            });
            let config = AgentConfig {
                api_key: secret.to_string(),
                ..test_config(&format!("http://{addr}/v1"))
            };
            let provider = OpenAICompatibleProvider::new(config).with_retry_delay_scale(0.001);
            let error = provider.chat(&[], &[], 5.0).await.unwrap_err();
            server.await.unwrap();
            assert_eq!(error.status, Some(status));
            assert!(error.message.contains(expected), "{}", error.message);
            assert!(!error.message.contains(secret), "{}", error.message);
            assert!(!error.message.contains("Bearer sk"), "{}", error.message);
        }
    }

    #[tokio::test]
    async fn missing_auth_key_status_message_differs() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.unwrap();
            let request = read_request(&mut stream).await.unwrap();
            assert!(!request.headers.contains("authorization"));
            respond(&mut stream, 401, "{\"error\":{\"message\":\"no key\"}}").await;
        });
        let config = AgentConfig {
            api_key: String::new(),
            ..test_config(&format!("http://{addr}/v1"))
        };
        let provider = OpenAICompatibleProvider::new(config);
        let error = provider.chat(&[], &[], 5.0).await.unwrap_err();
        server.await.unwrap();
        assert!(error.message.contains("模型服务要求认证，但当前未填写 API Key"));
    }

    #[tokio::test]
    async fn invalid_json_and_missing_fields_are_reported() {
        let cases = [
            (
                "not-json",
                "模型服务返回了无效 JSON",
            ),
            ("[]", "模型服务返回格式不正确"),
            ("{}", "模型服务未返回 choices"),
            ("{\"choices\":[]}", "模型服务未返回 choices"),
            (
                "{\"choices\":[{\"message\":null}]}",
                "模型服务返回了无效消息",
            ),
        ];
        for (body, expected) in cases {
            let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let addr = listener.local_addr().unwrap();
            let body = body.to_string();
            let server = tokio::spawn(async move {
                let (mut stream, _) = listener.accept().await.unwrap();
                let _ = read_request(&mut stream).await.unwrap();
                respond(&mut stream, 200, &body).await;
            });
            let provider =
                OpenAICompatibleProvider::new(test_config(&format!("http://{addr}/v1")));
            let error = provider.chat(&[], &[], 5.0).await.unwrap_err();
            server.await.unwrap();
            assert_eq!(error.message, expected);
        }
    }

    #[tokio::test]
    async fn connection_refused_is_localized_without_secret_or_query() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        drop(listener);
        let config = test_config(&format!(
            "http://{addr}/v1?token=sk-test-secret"
        ));
        let provider = OpenAICompatibleProvider::new(config);
        let error = provider.chat(&[], &[], 5.0).await.unwrap_err();
        assert!(error.message.starts_with("无法连接模型服务"), "{}", error.message);
        assert!(error.message.contains("拒绝连接"), "{}", error.message);
        assert!(error.message.contains(&addr.to_string()), "{}", error.message);
        assert!(!error.message.contains("sk-test-secret"));
        assert!(!error.message.contains("token="));
        assert!(!error.message.contains("os error"));
    }

    #[tokio::test]
    async fn request_timeout_is_localized() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            let (_stream, _) = listener.accept().await.unwrap();
            tokio::time::sleep(Duration::from_secs(3)).await;
        });
        let provider = OpenAICompatibleProvider::new(test_config(&format!(
            "http://{addr}/v1"
        )));
        let started = std::time::Instant::now();
        let error = provider.chat(&[], &[], 0.2).await.unwrap_err();
        server.abort();
        assert!(started.elapsed() < Duration::from_secs(2));
        assert!(error.message.contains("超时"), "{}", error.message);
        assert!(error.message.starts_with("无法连接模型服务"));
    }

    #[tokio::test]
    async fn cancellation_interrupts_blocked_request_and_retry_wait() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            let (_stream, _) = listener.accept().await.unwrap();
            tokio::time::sleep(Duration::from_secs(5)).await;
        });
        let cancel = CancellationToken::new();
        let config = test_config(&format!("http://{addr}/v1"));
        let provider = OpenAICompatibleProvider::with_cancel(config, cancel.clone());
        let waiter = cancel.clone();
        let started = std::time::Instant::now();
        let task = tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(80)).await;
            waiter.cancel();
        });
        let error = provider.chat(&[], &[], 10.0).await.unwrap_err();
        task.await.unwrap();
        server.abort();
        assert_eq!(error.message, "已取消");
        assert!(started.elapsed() < Duration::from_secs(2));

        // Cancelling during the retry backoff also surfaces 已取消 promptly.
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.unwrap();
            let _ = read_request(&mut stream).await.unwrap();
            respond(&mut stream, 500, "{}").await;
        });
        let cancel = CancellationToken::new();
        let config = test_config(&format!("http://{addr}/v1"));
        let provider = OpenAICompatibleProvider::with_cancel(config, cancel.clone());
        let waiter = cancel.clone();
        let task = tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(80)).await;
            waiter.cancel();
        });
        let started = std::time::Instant::now();
        let error = provider.chat(&[], &[], 10.0).await.unwrap_err();
        task.await.unwrap();
        server.abort();
        assert_eq!(error.message, "已取消");
        assert!(started.elapsed() < Duration::from_secs(2));
    }

    #[tokio::test]
    async fn request_timeout_retries_once_then_succeeds() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let attempts = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let attempts_clone = attempts.clone();
        let server = tokio::spawn(async move {
            let (mut first, _) = listener.accept().await.unwrap();
            let _ = read_request(&mut first).await;
            let hold = tokio::spawn(async move {
                let _stream = first;
                tokio::time::sleep(Duration::from_secs(2)).await;
            });
            attempts_clone.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            let (mut second, _) = listener.accept().await.unwrap();
            let _ = read_request(&mut second).await.unwrap();
            attempts_clone.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            respond(
                &mut second,
                200,
                "{\"choices\":[{\"message\":{\"role\":\"assistant\",\"content\":\"ok\"},\"finish_reason\":\"stop\"}],\"usage\":{\"total_tokens\":3}}",
            )
            .await;
            hold.abort();
        });
        let provider = OpenAICompatibleProvider::new(test_config(&format!(
            "http://{addr}/v1"
        )))
        .with_retry_delay_scale(0.001);
        let (message, usage) = provider.chat(&[], &[], 0.2).await.unwrap();
        server.await.unwrap();
        assert_eq!(attempts.load(std::sync::atomic::Ordering::SeqCst), 2);
        assert_eq!(message["content"], "ok");
        assert_eq!(usage["total_tokens"], 3);
    }

    #[tokio::test]
    async fn request_timeout_fails_after_single_retry() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let attempts = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let attempts_clone = attempts.clone();
        let server = tokio::spawn(async move {
            for _ in 0..2 {
                let (mut stream, _) = listener.accept().await.unwrap();
                let _ = read_request(&mut stream).await;
                attempts_clone.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                tokio::spawn(async move {
                    let _stream = stream;
                    tokio::time::sleep(Duration::from_secs(2)).await;
                });
            }
        });
        let config = AgentConfig {
            api_key: "sk-timeout-secret".to_string(),
            ..test_config(&format!("http://{addr}/v1?token=sk-timeout-secret"))
        };
        let provider = OpenAICompatibleProvider::new(config).with_retry_delay_scale(0.001);
        let error = provider.chat(&[], &[], 0.15).await.unwrap_err();
        server.await.unwrap();
        assert_eq!(attempts.load(std::sync::atomic::Ordering::SeqCst), 2);
        assert!(error.timed_out, "{}", error.message);
        assert!(error.message.starts_with("无法连接模型服务"), "{}", error.message);
        assert!(error.message.contains("超时"), "{}", error.message);
        assert!(!error.message.contains("sk-timeout-secret"));
        assert!(!error.message.contains("Bearer sk"));
        assert!(!error.message.contains("token="));
    }

    #[tokio::test]
    async fn auth_error_is_not_retried() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let attempts = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let attempts_clone = attempts.clone();
        let server = tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.unwrap();
            let _ = read_request(&mut stream).await.unwrap();
            attempts_clone.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            respond(&mut stream, 401, "{\"error\":{\"message\":\"bad key\"}}").await;
            drop(listener);
        });
        let provider = OpenAICompatibleProvider::new(test_config(&format!(
            "http://{addr}/v1"
        )))
        .with_retry_delay_scale(0.001);
        let error = provider.chat(&[], &[], 2.0).await.unwrap_err();
        server.await.unwrap();
        assert_eq!(attempts.load(std::sync::atomic::Ordering::SeqCst), 1);
        assert_eq!(error.status, Some(401));
        assert!(error.message.contains("模型服务认证失败"));
        assert!(!error.timed_out);
    }

    #[tokio::test]
    async fn cancellation_interrupts_timeout_retry_backoff_immediately() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let attempts = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let attempts_clone = attempts.clone();
        let server = tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.unwrap();
            let _ = read_request(&mut stream).await;
            attempts_clone.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            tokio::spawn(async move {
                let _stream = stream;
                tokio::time::sleep(Duration::from_secs(5)).await;
            });
            tokio::time::sleep(Duration::from_secs(5)).await;
        });
        let cancel = CancellationToken::new();
        let provider = OpenAICompatibleProvider::with_cancel(
            test_config(&format!("http://{addr}/v1")),
            cancel.clone(),
        )
        .with_retry_delay_scale(20.0);
        let waiter = cancel.clone();
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(250)).await;
            waiter.cancel();
        });
        let started = std::time::Instant::now();
        let error = provider.chat(&[], &[], 0.15).await.unwrap_err();
        server.abort();
        assert_eq!(error.message, "已取消");
        assert!(started.elapsed() < Duration::from_secs(2));
        assert_eq!(attempts.load(std::sync::atomic::Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn chat_attaches_internal_meta_without_reasoning_text() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.unwrap();
            let _ = read_request(&mut stream).await.unwrap();
            respond(
                &mut stream,
                200,
                "{\"choices\":[{\"message\":{\"role\":\"assistant\",\"content\":\"hello\",\"reasoning_content\":\"reasoning text\"},\"finish_reason\":\"stop\"}],\"usage\":{\"prompt_tokens\":2,\"completion_tokens\":1,\"total_tokens\":3}}",
            )
            .await;
        });
        let provider = OpenAICompatibleProvider::new(test_config(&format!(
            "http://{addr}/v1"
        )));
        let (message, _usage) = provider.chat(&[], &[], 5.0).await.unwrap();
        server.await.unwrap();
        assert_eq!(message["content"], "hello");
        assert!(message.get("reasoning_content").is_none());
        assert_eq!(message["_meta"]["finish_reason"], "stop");
        assert_eq!(message["_meta"]["reasoning_chars"], 14);
        assert!(!message.to_string().contains("reasoning text"));
    }

    #[tokio::test]
    async fn test_connection_reports_models_and_key_isolation() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let captured = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let captured_clone = captured.clone();
        let server = tokio::spawn(async move {
            for index in 0..2 {
                let (mut stream, _) = listener.accept().await.unwrap();
                let request = read_request(&mut stream).await.unwrap();
                captured_clone.lock().unwrap().push(request);
                if index == 0 {
                    respond(
                        &mut stream,
                        200,
                        "{\"data\":[{\"id\":\"mock-model\"},{\"id\":\"other\"}]}",
                    )
                    .await;
                } else {
                    respond(&mut stream, 200, "{\"models\":[\"mock-model\"]}").await;
                }
            }
        });
        let base = format!("http://{addr}/v1");
        let config = test_config(&base);
        let first = test_provider_connection(&config, None).await;
        assert_eq!(first["ok"], true);
        assert_eq!(first["models"], json!(["mock-model", "other"]));
        assert_eq!(first["model_available"], true);
        assert_eq!(first["message"], "连接成功");

        // New base URL override must not forward the saved key.
        let new_base = format!("http://{addr}/v2");
        let second = test_provider_connection(
            &config,
            Some(&json!({"base_url": new_base, "model": "missing"})),
        )
        .await;
        server.await.unwrap();
        assert_eq!(second["ok"], true);
        assert_eq!(second["model_available"], false);
        assert_eq!(second["message"], "连接成功，但未在模型列表中看到该模型");
        let requests = captured.lock().unwrap();
        assert_eq!(requests[0].method, "GET");
        assert_eq!(requests[0].path, "/v1/models");
        assert!(requests[0]
            .headers
            .contains("authorization: bearer sk-test-secret"));
        assert_eq!(requests[1].path, "/v2/models");
        assert!(!requests[1].headers.contains("authorization"));
    }

    #[tokio::test]
    async fn test_connection_validates_url_and_redacts_errors() {
        let config = test_config("http://127.0.0.1:9/v1");
        let invalid =
            test_provider_connection(&config, Some(&json!({"base_url": "ftp://x"})))
                .await;
        assert_eq!(invalid["ok"], false);
        assert_eq!(invalid["error"], "Base URL 必须是 http(s) 地址");

        let secret = "sk-secret-override";
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.unwrap();
            let _ = read_request(&mut stream).await.unwrap();
            respond(
                &mut stream,
                401,
                &format!("{{\"error\":{{\"message\":\"bad key {secret}\"}}}}"),
            )
            .await;
        });
        let overrides = json!({
            "base_url": format!("http://{addr}/v1"),
            "api_key": secret,
        });
        let result = test_provider_connection(&config, Some(&overrides)).await;
        server.await.unwrap();
        assert_eq!(result["ok"], false);
        let text = result.to_string();
        assert!(text.contains("模型服务认证失败"));
        assert!(!text.contains(secret));
    }

    #[tokio::test]
    async fn vision_tool_probe_detects_color_tool_and_failure_modes() {
        let replies = [
            json!({
                "choices": [{"message": {"role": "assistant", "content": null, "tool_calls": [
                    {"id": "c1", "type": "function", "function": {"name": "report_shape_color", "arguments": "{\"color\":\"red\"}"}}
                ]}}],
                "usage": {"prompt_tokens": 1, "completion_tokens": 1, "total_tokens": 2}
            }),
            json!({
                "choices": [{"message": {"role": "assistant", "content": null, "tool_calls": [
                    {"id": "c1", "type": "function", "function": {"name": "report_shape_color", "arguments": "{\"color\":\"blue\"}"}}
                ]}}]
            }),
            json!({"choices": [{"message": {"role": "assistant", "content": "no tools"}}]}),
        ];
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let captured = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let captured_clone = captured.clone();
        let server = tokio::spawn(async move {
            for reply in replies {
                let (mut stream, _) = listener.accept().await.unwrap();
                let request = read_request(&mut stream).await.unwrap();
                captured_clone.lock().unwrap().push(request);
                respond(&mut stream, 200, &reply.to_string()).await;
            }
        });
        let config = test_config(&format!("http://{addr}/v1"));
        let red = test_vision_tool_calling(&config).await;
        assert_eq!(red["ok"], true);
        assert_eq!(red["tool_calling"], true);
        assert_eq!(red["vision"], true);
        assert_eq!(red["detected_color"], "red");
        assert_eq!(red["message"], "图像输入与工具调用正常");

        let blue = test_vision_tool_calling(&config).await;
        assert_eq!(blue["ok"], false);
        assert_eq!(blue["tool_calling"], true);
        assert_eq!(blue["vision"], false);
        assert_eq!(blue["detected_color"], "blue");
        assert_eq!(blue["message"], "模型调用了工具，但未能正确识别测试图像颜色");

        let text = test_vision_tool_calling(&config).await;
        server.await.unwrap();
        assert_eq!(text["ok"], false);
        assert_eq!(text["tool_calling"], false);
        assert_eq!(text["vision"], false);
        assert_eq!(text["detected_color"], Value::Null);
        assert_eq!(text["message"], "模型未调用工具，可能不支持 tool calling 或图像输入");

        let requests = captured.lock().unwrap();
        let body: Value = serde_json::from_str(&requests[0].body).unwrap();
        let user = &body["messages"][1]["content"];
        let image_url = &user[1]["image_url"]["url"];
        assert!(image_url
            .as_str()
            .unwrap()
            .starts_with("data:image/png;base64,"));
        assert_eq!(body["tools"][0]["function"]["name"], "report_shape_color");
        assert!(requests[0]
            .headers
            .contains("authorization: bearer sk-test-secret"));
    }

    #[tokio::test]
    async fn vision_probe_redacts_secret_on_error() {
        let secret = "sk-test-secret";
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.unwrap();
            let _ = read_request(&mut stream).await.unwrap();
            respond(
                &mut stream,
                401,
                &format!("{{\"error\":{{\"message\":\"bad {secret}\"}}}}"),
            )
            .await;
        });
        let config = test_config(&format!("http://{addr}/v1"));
        let result = test_vision_tool_calling(&config).await;
        server.await.unwrap();
        assert_eq!(result["ok"], false);
        assert_eq!(result["tool_calling"], false);
        assert_eq!(result["vision"], false);
        let text = result.to_string();
        assert!(text.contains("模型服务认证失败"));
        assert!(!text.contains(secret));
    }

    #[tokio::test]
    async fn trait_object_and_injected_cancel_work() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.unwrap();
            let _ = read_request(&mut stream).await.unwrap();
            respond(
                &mut stream,
                200,
                "{\"choices\":[{\"message\":{\"role\":\"assistant\",\"content\":\"done\"}}]}",
            )
            .await;
        });
        let config = test_config(&format!("http://{addr}/v1"));
        let provider: std::sync::Arc<dyn AgentProvider> =
            std::sync::Arc::new(OpenAICompatibleProvider::new(config));
        let cancel = CancellationToken::new();
        let (message, _usage) = provider
            .chat(vec![], vec![], 5.0, cancel)
            .await
            .unwrap();
        server.await.unwrap();
        assert_eq!(message["content"], "done");
    }
    #[test]
    fn opencode_base_detection_requires_opencode_host() {
        assert!(is_opencode_base("https://opencode.ai/inference/go/openai/v1"));
        assert!(is_opencode_base("https://opencode.ai/inference/go/openai/v1/chat/completions"));
        assert!(!is_opencode_base("https://api.openai.com/v1"));
        assert!(!is_opencode_base("https://example.com/opencode.ai/v1"));
        assert!(!is_opencode_base("not-a-url"));
    }

    #[tokio::test]
    async fn opencode_session_header_is_sent_when_configured() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let captured = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let captured_clone = captured.clone();
        let server = tokio::spawn(async move {
            for _ in 0..2 {
                let (mut stream, _) = listener.accept().await.unwrap();
                let request = read_request(&mut stream).await.unwrap();
                captured_clone.lock().unwrap().push(request);
                respond(&mut stream, 200, "{\"choices\":[{\"message\":{\"role\":\"assistant\",\"content\":\"ok\"}}]}").await;
            }
        });
        let base = format!("http://{addr}/v1");
        let payload = json!({"model": "mock-model", "messages": []});
        // Without an OpenCode session the helper sends no routing header.
        let first = http_json(
            &format!("{base}/chat/completions"),
            Some(&payload),
            "sk-test-secret",
            5.0,
            None,
            None,
            None,
        )
        .await
        .unwrap();
        assert!(first.get("choices").is_some());
        // With one it is attached, and the same value can be reused by the
        // provider for consecutive turns of a conversation.
        let second = http_json(
            &format!("{base}/chat/completions"),
            Some(&payload),
            "sk-test-secret",
            5.0,
            None,
            None,
            Some("session-abc"),
        )
        .await
        .unwrap();
        assert!(second.get("choices").is_some());
        server.await.unwrap();
        let requests = captured.lock().unwrap();
        assert!(!requests[0].headers.contains("x-opencode-session"));
        assert!(requests[1]
            .headers
            .contains("x-opencode-session: session-abc"));
    }

}
