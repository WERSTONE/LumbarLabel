//! Configuration loading, validation and error types for the annotation agent.
//!
//! Mirrors ``src/lumbarlabel/core/agent/config.py``.

use std::collections::HashMap;
use std::fmt;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};

use regex::Regex;
use serde_json::{Map, Number, Value};
use url::Url;

use crate::json_util::{py_str, py_truthy};

pub const DEFAULT_BASE_URL: &str = "https://api.openai.com/v1";
pub const DEFAULT_MAX_STEPS: i64 = 24;
pub const DEFAULT_TIMEOUT_S: i64 = 90;
pub const MAX_JOBS: i64 = 24;
pub const DEFAULT_TRACK_FRAMES: i64 = 3;
pub const MAX_TRACK_FRAMES: i64 = 10;

static CONFIG_WRITE_LOCK: Mutex<()> = Mutex::new(());

fn auth_header_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r#"(?i)(authorization\s*[:=]\s*)(?:bearer\s+)?[^\s"',;]+"#)
            .expect("valid auth header regex")
    })
}

fn bearer_prefix_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r#"(?i)\b(bearer)\s+([^\s"',;]+)"#).expect("valid bearer regex")
    })
}

fn is_word_char(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

fn is_excluded_bearer_token(token: &str) -> bool {
    let lower = token.to_lowercase();
    for word in ["token", "auth", "authentication", "credential", "credentials"] {
        if let Some(rest) = lower.strip_prefix(word) {
            let boundary = rest
                .chars()
                .next()
                .map(|c| !is_word_char(c))
                .unwrap_or(true);
            if boundary {
                return true;
            }
        }
    }
    false
}

/// Remove raw API keys, Bearer tokens and Authorization values from text.
///
/// Equivalent to Python ``redact_secrets(text, *secrets)``.
pub fn redact_secrets(text: &str, secrets: &[&str]) -> String {
    let mut result = text.to_string();
    for secret in secrets {
        let trimmed = secret.trim();
        if trimmed.is_empty() {
            continue;
        }
        result = result.replace(trimmed, "[REDACTED]");
        if *secret != trimmed {
            result = result.replace(*secret, "[REDACTED]");
        }
    }
    let auth = auth_header_re().replace_all(&result, "${1}[REDACTED]");
    result = auth.into_owned();

    // Rust's regex crate has no lookahead, so emulate Python's
    // `_BEARER_RE` negative lookahead manually.
    let mut out = String::with_capacity(result.len());
    let mut cursor = 0usize;
    for captures in bearer_prefix_re().captures_iter(&result) {
        let Some(full) = captures.get(0) else {
            continue;
        };
        let Some(prefix) = captures.get(1) else {
            continue;
        };
        let Some(token) = captures.get(2) else {
            continue;
        };
        if is_excluded_bearer_token(token.as_str()) {
            continue;
        }
        out.push_str(&result[cursor..full.start()]);
        out.push_str(prefix.as_str());
        out.push_str(" [REDACTED]");
        cursor = full.end();
    }
    out.push_str(&result[cursor..]);
    out
}

/// Provider/network error with a user-safe message.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProviderError {
    pub message: String,
    pub status: Option<u16>,
    /// True when the failure was a connect/request timeout. Used internally by
    /// the provider retry loop; never surfaced as raw reqwest details.
    pub timed_out: bool,
}

impl ProviderError {
    pub fn new(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
            status: None,
            timed_out: false,
        }
    }

    pub fn with_status(message: impl Into<String>, status: Option<u16>) -> Self {
        Self {
            message: message.into(),
            status,
            timed_out: false,
        }
    }

    pub fn timeout(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
            status: None,
            timed_out: true,
        }
    }

    pub fn status(&self) -> Option<u16> {
        self.status
    }

    pub fn timed_out(&self) -> bool {
        self.timed_out
    }
}

impl fmt::Display for ProviderError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for ProviderError {}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AgentConfig {
    pub enabled: bool,
    pub provider: String,
    pub base_url: String,
    pub model: String,
    pub api_key: String,
    pub api_key_source: String,
    pub max_steps: i64,
    pub timeout_s: i64,
}

impl Default for AgentConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            provider: "openai_compatible".to_string(),
            base_url: DEFAULT_BASE_URL.to_string(),
            model: String::new(),
            api_key: String::new(),
            api_key_source: "none".to_string(),
            max_steps: DEFAULT_MAX_STEPS,
            timeout_s: DEFAULT_TIMEOUT_S,
        }
    }
}

pub type EnvMap = HashMap<String, String>;

fn env_lookup(env: Option<&EnvMap>, name: &str) -> Option<String> {
    match env {
        Some(map) => map.get(name).cloned(),
        None => std::env::var(name).ok(),
    }
}

fn env_home(env: Option<&EnvMap>) -> PathBuf {
    if cfg!(windows) {
        if let Some(profile) = env_lookup(env, "USERPROFILE") {
            if !profile.is_empty() {
                return PathBuf::from(profile);
            }
        }
        if let (Some(drive), Some(path)) = (
            env_lookup(env, "HOMEDRIVE"),
            env_lookup(env, "HOMEPATH"),
        ) {
            if !drive.is_empty() && !path.is_empty() {
                return PathBuf::from(format!("{drive}{path}"));
            }
        }
        if let Some(home) = env_lookup(env, "HOME") {
            if !home.is_empty() {
                return PathBuf::from(home);
            }
        }
        return PathBuf::new();
    }
    if let Some(home) = env_lookup(env, "HOME") {
        if !home.is_empty() {
            return PathBuf::from(home);
        }
    }
    PathBuf::new()
}

fn expand_user_with_env(path: &Path, env: Option<&EnvMap>) -> PathBuf {
    let text = path.to_string_lossy();
    if text == "~" {
        return env_home(env);
    }
    let rest = if let Some(rest) = text.strip_prefix("~/") {
        Some(rest)
    } else if cfg!(windows) {
        text.strip_prefix("~\\")
    } else {
        None
    };
    if let Some(rest) = rest {
        return env_home(env).join(rest);
    }
    path.to_path_buf()
}

/// Return the default agent config file path (live process environment).
pub fn default_config_path() -> PathBuf {
    default_config_path_with_env(None)
}

/// Return the default agent config file path with an injectable environment map.
pub fn default_config_path_with_env(env: Option<&EnvMap>) -> PathBuf {
    if let Some(raw) = env_lookup(env, "LUMBARLABEL_AGENT_CONFIG") {
        if !raw.is_empty() {
            return expand_user_with_env(Path::new(&raw), env);
        }
    }
    let base = match env_lookup(env, "LUMBARLABEL_CONFIG_DIR") {
        Some(raw) if !raw.is_empty() => expand_user_with_env(Path::new(&raw), env),
        _ => crate::app_settings::default_config_dir_with_env(env),
    };
    base.join("agent.json")
}

fn env_bool_from(
    name: &str,
    default: Option<bool>,
    env: Option<&EnvMap>,
) -> Option<bool> {
    let Some(raw) = env_lookup(env, name) else {
        return default;
    };
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return default;
    }
    Some(matches!(
        trimmed.to_ascii_lowercase().as_str(),
        "1" | "true" | "yes" | "on"
    ))
}

/// Read a boolean environment variable with Python ``_env_bool`` semantics.
pub fn env_bool(name: &str, default: Option<bool>) -> Option<bool> {
    env_bool_from(name, default, None)
}

fn parse_int_value(value: &Value) -> Option<i64> {
    match value {
        Value::Null => None,
        Value::Bool(flag) => Some(if *flag { 1 } else { 0 }),
        Value::Number(number) => {
            if let Some(i) = number.as_i64() {
                return Some(i);
            }
            if let Some(u) = number.as_u64() {
                return i64::try_from(u).ok();
            }
            let f = number.as_f64()?;
            if !f.is_finite() {
                return None;
            }
            Some(f.trunc() as i64)
        }
        Value::String(text) => text.trim().parse::<i64>().ok(),
        Value::Array(_) | Value::Object(_) => None,
    }
}

/// Clamp an arbitrary JSON value into ``[low, high]`` with Python ``_clamp_int``
/// behaviour (invalid/missing values fall back to ``fallback``).
pub fn clamp_int(
    value: Option<&Value>,
    low: i64,
    high: i64,
    fallback: i64,
) -> i64 {
    match value.and_then(parse_int_value) {
        Some(number) => number.max(low).min(high),
        None => fallback,
    }
}

/// Read the persisted config JSON object. Missing/corrupt/non-object files are
/// treated as an empty config without touching the file.
pub fn read_config_file(path: Option<&Path>) -> Map<String, Value> {
    let target = match path {
        Some(path) => path.to_path_buf(),
        None => default_config_path(),
    };
    let Ok(text) = fs::read_to_string(&target) else {
        return Map::new();
    };
    let Ok(value) = serde_json::from_str::<Value>(&text) else {
        return Map::new();
    };
    match value {
        Value::Object(map) => map,
        _ => Map::new(),
    }
}

/// Validate/normalize a base URL. Returns the trimmed URL without trailing
/// slashes.
pub fn normalize_base_url(value: &str) -> Result<String, String> {
    let text = value.trim();
    if text.is_empty() {
        return Err("Base URL 不能为空".to_string());
    }
    let parsed = match Url::parse(text) {
        Ok(parsed) => parsed,
        Err(_) => return Err("Base URL 必须是 http(s) 地址".to_string()),
    };
    let scheme = parsed.scheme();
    if (scheme != "http" && scheme != "https") || parsed.host_str().is_none() {
        return Err("Base URL 必须是 http(s) 地址".to_string());
    }
    Ok(text.trim_end_matches('/').to_string())
}

fn truthy_string(
    data: &Map<String, Value>,
    key: &str,
    default: &str,
) -> String {
    match data.get(key) {
        Some(value) if py_truthy(value) => py_str(value),
        _ => default.to_string(),
    }
}

fn trimmed_slash(text: &str) -> String {
    text.trim().trim_end_matches('/').to_string()
}

/// Load configuration using the live process environment.
pub fn load_config(path: Option<&Path>) -> AgentConfig {
    load_config_with_env(path, None)
}

/// Load configuration from an explicit path with an injectable environment map.
pub fn load_config_from(path: &Path, env: &EnvMap) -> AgentConfig {
    load_config_with_env(Some(path), Some(env))
}

/// Load configuration using an optional environment map. When ``env`` is
/// ``Some`` the process environment is ignored, which makes tests fully
/// deterministic and safe to run in parallel.
pub fn load_config_with_env(
    path: Option<&Path>,
    env: Option<&EnvMap>,
) -> AgentConfig {
    let data = read_config_file(path);
    let env_enabled = env_bool_from("LUMBARLABEL_AGENT_ENABLED", None, env);
    let enabled = match env_enabled {
        Some(flag) => flag,
        None => data.get("enabled").map(py_truthy).unwrap_or(false),
    };
    let file_base_url = trimmed_slash(&truthy_string(
        &data,
        "base_url",
        DEFAULT_BASE_URL,
    ));
    let env_base_url =
        env_lookup(env, "LUMBARLABEL_AGENT_BASE_URL").unwrap_or_default();
    let base_url_raw = if !env_base_url.is_empty() {
        env_base_url.clone()
    } else {
        file_base_url.clone()
    };
    let mut base_url = trimmed_slash(&base_url_raw);
    if base_url.is_empty() {
        base_url = DEFAULT_BASE_URL.to_string();
    }
    let model = match env_lookup(env, "LUMBARLABEL_AGENT_MODEL") {
        Some(raw) if !raw.is_empty() => raw,
        _ => truthy_string(&data, "model", ""),
    }
    .trim()
    .to_string();
    let env_key = env_lookup(env, "LUMBARLABEL_AGENT_API_KEY").unwrap_or_default();
    let mut file_key = truthy_string(&data, "api_key", "");
    // Never forward a key saved for the file-configured endpoint to a
    // different endpoint selected through the environment.
    if !env_base_url.is_empty()
        && trimmed_slash(&env_base_url) != file_base_url
    {
        file_key.clear();
    }
    let api_key = if !env_key.is_empty() {
        env_key.clone()
    } else {
        file_key.clone()
    };
    let key_source = if !env_key.is_empty() {
        "env"
    } else if !file_key.is_empty() {
        "file"
    } else {
        "none"
    };
    let max_value: Option<Value> =
        env_lookup(env, "LUMBARLABEL_AGENT_MAX_STEPS")
            .filter(|raw| !raw.is_empty())
            .map(Value::String)
            .or_else(|| data.get("max_steps").cloned());
    let max_steps = clamp_int(
        max_value.as_ref(),
        2,
        40,
        DEFAULT_MAX_STEPS,
    );
    let timeout_value: Option<Value> =
        env_lookup(env, "LUMBARLABEL_AGENT_TIMEOUT_S")
            .filter(|raw| !raw.is_empty())
            .map(Value::String)
            .or_else(|| data.get("timeout_s").cloned());
    let timeout_s = clamp_int(
        timeout_value.as_ref(),
        10,
        300,
        DEFAULT_TIMEOUT_S,
    );
    AgentConfig {
        enabled,
        provider: "openai_compatible".to_string(),
        base_url,
        model,
        api_key: api_key.trim().to_string(),
        api_key_source: key_source.to_string(),
        max_steps,
        timeout_s,
    }
}

/// Public JSON view of the configuration; never includes the raw API key.
pub fn config_to_public(config: &AgentConfig) -> Value {
    let mut map = Map::new();
    map.insert("enabled".to_string(), Value::Bool(config.enabled));
    map.insert(
        "configured".to_string(),
        Value::Bool(
            config.enabled
                && !config.base_url.is_empty()
                && !config.model.is_empty(),
        ),
    );
    map.insert(
        "provider".to_string(),
        Value::String(config.provider.clone()),
    );
    map.insert(
        "base_url".to_string(),
        Value::String(config.base_url.clone()),
    );
    map.insert("model".to_string(), Value::String(config.model.clone()));
    map.insert(
        "has_api_key".to_string(),
        Value::Bool(!config.api_key.is_empty()),
    );
    map.insert(
        "key_source".to_string(),
        Value::String(config.api_key_source.clone()),
    );
    map.insert(
        "max_steps".to_string(),
        Value::Number(Number::from(config.max_steps)),
    );
    map.insert(
        "timeout_s".to_string(),
        Value::Number(Number::from(config.timeout_s)),
    );
    Value::Object(map)
}

fn update_field<'a>(updates: &'a Value, key: &str) -> Option<&'a Value> {
    updates
        .as_object()
        .and_then(|map| map.get(key))
        .filter(|value| !value.is_null())
}

fn write_config_atomic(target: &Path, data: &Map<String, Value>) -> Result<(), String> {
    let parent = target.parent().ok_or_else(|| {
        format!("无效的配置路径：{}", target.display())
    })?;
    fs::create_dir_all(parent).map_err(|err| {
        format!("无法创建配置目录 {}：{err}", parent.display())
    })?;
    let content = serde_json::to_string_pretty(&Value::Object(data.clone()))
        .map_err(|err| format!("无法序列化配置：{err}"))?;
    let name = target
        .file_name()
        .map(|value| value.to_string_lossy().into_owned())
        .unwrap_or_else(|| "agent.json".to_string());
    let temp_name = format!(
        ".{name}.{}.{}.tmp",
        std::process::id(),
        uuid::Uuid::new_v4().simple()
    );
    let temp_path = parent.join(temp_name);
    let write_result = (|| -> Result<(), std::io::Error> {
        let mut options = OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let mut file = options.open(&temp_path)?;
        file.write_all(content.as_bytes())?;
        file.flush()?;
        file.sync_all()?;
        drop(file);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&temp_path, fs::Permissions::from_mode(0o600))?;
        }
        fs::rename(&temp_path, target)?;
        Ok(())
    })();
    if let Err(err) = write_result {
        let _ = fs::remove_file(&temp_path);
        return Err(format!(
            "无法写入配置文件 {}：{err}",
            target.display()
        ));
    }
    Ok(())
}

/// Validate and atomically persist configuration updates using the live
/// environment (mirrors Python ``save_config``). Returns the freshly reloaded
/// configuration.
pub fn save_config(
    updates: &Value,
    path: Option<&Path>,
) -> Result<AgentConfig, String> {
    save_config_with_env(updates, path, None)
}

/// Save configuration with an explicit path and injectable environment map.
pub fn save_config_from(
    updates: &Value,
    path: &Path,
    env: &EnvMap,
) -> Result<AgentConfig, String> {
    save_config_with_env(updates, Some(path), Some(env))
}

pub fn save_config_with_env(
    updates: &Value,
    path: Option<&Path>,
    env: Option<&EnvMap>,
) -> Result<AgentConfig, String> {
    if !updates.is_object() {
        return Err("配置更新必须是对象".to_string());
    }
    let target = match path {
        Some(path) => path.to_path_buf(),
        None => default_config_path_with_env(env),
    };
    let _guard = CONFIG_WRITE_LOCK
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let mut data = read_config_file(Some(&target));
    let old_base_url = trimmed_slash(&truthy_string(
        &data,
        "base_url",
        DEFAULT_BASE_URL,
    ));
    let mut base_url_changed = false;

    if let Some(value) = update_field(updates, "enabled") {
        match value {
            Value::Bool(flag) => {
                data.insert("enabled".to_string(), Value::Bool(*flag));
            }
            _ => return Err("enabled 必须是布尔值".to_string()),
        }
    }
    if let Some(value) = update_field(updates, "base_url") {
        let Value::String(raw) = value else {
            return Err("base_url 必须是字符串".to_string());
        };
        let trimmed = raw.trim();
        let new_base_url = if trimmed.is_empty() {
            DEFAULT_BASE_URL.to_string()
        } else {
            normalize_base_url(trimmed)?
        };
        base_url_changed = new_base_url != old_base_url;
        data.insert(
            "base_url".to_string(),
            Value::String(new_base_url),
        );
    }
    if let Some(value) = update_field(updates, "model") {
        let Value::String(raw) = value else {
            return Err("model 必须是字符串".to_string());
        };
        let model = raw.trim();
        if model.chars().count() > 200 {
            return Err("model 不能超过 200 个字符".to_string());
        }
        data.insert(
            "model".to_string(),
            Value::String(model.to_string()),
        );
    }
    if let Some(value) = update_field(updates, "max_steps") {
        let steps = clamp_int(Some(value), 2, 40, DEFAULT_MAX_STEPS);
        data.insert(
            "max_steps".to_string(),
            Value::Number(Number::from(steps)),
        );
    }
    if let Some(value) = update_field(updates, "timeout_s") {
        let timeout = clamp_int(Some(value), 10, 300, DEFAULT_TIMEOUT_S);
        data.insert(
            "timeout_s".to_string(),
            Value::Number(Number::from(timeout)),
        );
    }
    let clear_key = updates
        .get("clear_api_key")
        .map(py_truthy)
        .unwrap_or(false);
    if clear_key {
        data.insert("api_key".to_string(), Value::String(String::new()));
    } else if let Some(value) = update_field(updates, "api_key") {
        let Value::String(raw) = value else {
            return Err("api_key 必须是字符串".to_string());
        };
        let key = raw.trim();
        if key.chars().count() > 500 {
            return Err("api_key 过长".to_string());
        }
        if !key.is_empty() {
            data.insert(
                "api_key".to_string(),
                Value::String(key.to_string()),
            );
        } else if base_url_changed {
            data.insert("api_key".to_string(), Value::String(String::new()));
        }
    } else if base_url_changed {
        // Never forward a saved key to a different endpoint implicitly.
        data.insert("api_key".to_string(), Value::String(String::new()));
    }
    write_config_atomic(&target, &data)?;
    Ok(load_config_with_env(Some(&target), env))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use tempfile::tempdir;

    fn empty_env() -> EnvMap {
        HashMap::new()
    }

    #[test]
    fn default_config_and_public_view() {
        let temp = tempdir().unwrap();
        let path = temp.path().join("missing").join("agent.json");
        let config = load_config_from(&path, &empty_env());
        assert!(!config.enabled);
        assert_eq!(config.provider, "openai_compatible");
        assert_eq!(config.base_url, DEFAULT_BASE_URL);
        assert_eq!(config.model, "");
        assert_eq!(config.api_key, "");
        assert_eq!(config.api_key_source, "none");
        assert_eq!(config.max_steps, DEFAULT_MAX_STEPS);
        assert_eq!(config.timeout_s, DEFAULT_TIMEOUT_S);
        let public = config_to_public(&config);
        assert_eq!(public["enabled"], false);
        assert_eq!(public["configured"], false);
        assert_eq!(public["provider"], "openai_compatible");
        assert_eq!(public["has_api_key"], false);
        assert_eq!(public["key_source"], "none");
        assert!(public.get("api_key").is_none());
    }

    #[test]
    fn save_and_load_roundtrip_and_public_hides_secret() {
        let temp = tempdir().unwrap();
        let path = temp.path().join("config").join("agent.json");
        let env = empty_env();
        let saved = save_config_from(
            &json!({
                "enabled": true,
                "base_url": "http://127.0.0.1:9/v1/",
                "model": "  fake-vision  ",
                "api_key": "  test-secret-key ",
                "max_steps": 6,
                "timeout_s": 45,
            }),
            &path,
            &env,
        )
        .unwrap();
        assert!(saved.enabled);
        assert_eq!(saved.base_url, "http://127.0.0.1:9/v1");
        assert_eq!(saved.model, "fake-vision");
        assert_eq!(saved.api_key, "test-secret-key");
        assert_eq!(saved.api_key_source, "file");
        assert_eq!(saved.max_steps, 6);
        assert_eq!(saved.timeout_s, 45);

        let raw = fs::read_to_string(&path).unwrap();
        assert!(raw.contains("\n  \"enabled\""));
        assert!(!raw.ends_with('\n'));
        assert!(raw.contains("test-secret-key"));
        let leftovers: Vec<_> = fs::read_dir(path.parent().unwrap())
            .unwrap()
            .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
            .filter(|name| name.ends_with(".tmp"))
            .collect();
        assert!(leftovers.is_empty(), "leftover temp files: {leftovers:?}");

        let loaded = load_config_from(&path, &env);
        assert_eq!(loaded, saved);
        let public = config_to_public(&loaded);
        assert_eq!(public["configured"], true);
        assert_eq!(public["has_api_key"], true);
        assert_eq!(public["key_source"], "file");
        assert_eq!(public["max_steps"], 6);
        assert_eq!(public["timeout_s"], 45);
        let text = public.to_string();
        assert!(!text.contains("test-secret-key"));
        assert!(public.get("api_key").is_none());
    }

    #[test]
    fn base_url_change_clears_saved_key_unless_new_key_given() {
        let temp = tempdir().unwrap();
        let path = temp.path().join("agent.json");
        let env = empty_env();
        save_config_from(
            &json!({
                "enabled": true,
                "base_url": "http://127.0.0.1:9/v1",
                "model": "vision",
                "api_key": "saved-key",
            }),
            &path,
            &env,
        )
        .unwrap();

        let changed = save_config_from(
            &json!({"base_url": "http://127.0.0.1:10/v1"}),
            &path,
            &env,
        )
        .unwrap();
        assert_eq!(changed.base_url, "http://127.0.0.1:10/v1");
        assert_eq!(changed.api_key, "");
        assert_eq!(changed.api_key_source, "none");
        assert_eq!(config_to_public(&changed)["has_api_key"], false);

        let updated = save_config_from(
            &json!({
                "base_url": "http://127.0.0.1:11/v1",
                "api_key": "new-key",
            }),
            &path,
            &env,
        )
        .unwrap();
        assert_eq!(updated.api_key, "new-key");
        assert_eq!(updated.api_key_source, "file");

        let kept = save_config_from(
            &json!({"model": "other-model"}),
            &path,
            &env,
        )
        .unwrap();
        assert_eq!(kept.api_key, "new-key");
        assert_eq!(kept.model, "other-model");

        // Empty api_key on an unchanged base URL keeps the stored key.
        let kept2 = save_config_from(&json!({"api_key": "  "}), &path, &env)
            .unwrap();
        assert_eq!(kept2.api_key, "new-key");

        // clear_api_key clears the file key.
        let cleared =
            save_config_from(&json!({"clear_api_key": true}), &path, &env)
                .unwrap();
        assert_eq!(cleared.api_key, "");
        assert_eq!(cleared.api_key_source, "none");
        assert_eq!(config_to_public(&cleared)["has_api_key"], false);

        // clear wins over a simultaneously supplied api_key.
        let both = save_config_from(
            &json!({"clear_api_key": true, "api_key": "ignored"}),
            &path,
            &env,
        )
        .unwrap();
        assert_eq!(both.api_key, "");
    }

    #[test]
    fn env_overrides_priority_and_cross_endpoint_key_isolation() {
        let temp = tempdir().unwrap();
        let path = temp.path().join("config").join("agent.json");
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(
            &path,
            serde_json::to_string_pretty(&json!({
                "enabled": true,
                "base_url": "https://provider-a.example/v1",
                "model": "file-model",
                "api_key": "file-secret",
                "max_steps": 5,
                "timeout_s": 30,
            }))
            .unwrap(),
        )
        .unwrap();

        let mut env = EnvMap::new();
        env.insert(
            "LUMBARLABEL_AGENT_BASE_URL".to_string(),
            "https://provider-b.example/v1/".to_string(),
        );
        let config = load_config_from(&path, &env);
        assert_eq!(config.base_url, "https://provider-b.example/v1");
        assert_eq!(config.api_key, "");
        assert_eq!(config.api_key_source, "none");

        env.insert(
            "LUMBARLABEL_AGENT_API_KEY".to_string(),
            "env-secret".to_string(),
        );
        let config = load_config_from(&path, &env);
        assert_eq!(config.api_key, "env-secret");
        assert_eq!(config.api_key_source, "env");

        env.insert(
            "LUMBARLABEL_AGENT_BASE_URL".to_string(),
            "https://provider-a.example/v1".to_string(),
        );
        env.remove("LUMBARLABEL_AGENT_API_KEY");
        let same = load_config_from(&path, &env);
        assert_eq!(same.base_url, "https://provider-a.example/v1");
        assert_eq!(same.api_key, "file-secret");
        assert_eq!(same.api_key_source, "file");

        env.insert(
            "LUMBARLABEL_AGENT_BASE_URL".to_string(),
            "https://provider-a.example/v1/".to_string(),
        );
        env.insert(
            "LUMBARLABEL_AGENT_MODEL".to_string(),
            "env-model".to_string(),
        );
        env.insert(
            "LUMBARLABEL_AGENT_ENABLED".to_string(),
            "false".to_string(),
        );
        env.insert(
            "LUMBARLABEL_AGENT_MAX_STEPS".to_string(),
            "100".to_string(),
        );
        env.insert(
            "LUMBARLABEL_AGENT_TIMEOUT_S".to_string(),
            "1".to_string(),
        );
        let overridden = load_config_from(&path, &env);
        assert!(!overridden.enabled);
        assert_eq!(overridden.model, "env-model");
        assert_eq!(overridden.max_steps, 40);
        assert_eq!(overridden.timeout_s, 10);
        // Same endpoint keeps the file key.
        assert_eq!(overridden.api_key, "file-secret");
        assert_eq!(overridden.api_key_source, "file");

        // Empty env values fall back to file values; invalid numbers fall back
        // to defaults (not the file value), matching Python's `or` semantics.
        env.insert("LUMBARLABEL_AGENT_MODEL".to_string(), String::new());
        env.insert(
            "LUMBARLABEL_AGENT_MAX_STEPS".to_string(),
            "not-a-number".to_string(),
        );
        let fallback = load_config_from(&path, &env);
        assert_eq!(fallback.model, "file-model");
        assert_eq!(fallback.max_steps, DEFAULT_MAX_STEPS);
    }

    #[test]
    fn env_key_wins_even_if_save_clears_file_key() {
        let temp = tempdir().unwrap();
        let path = temp.path().join("agent.json");
        let mut env = EnvMap::new();
        env.insert(
            "LUMBARLABEL_AGENT_API_KEY".to_string(),
            "env-secret".to_string(),
        );
        let config = save_config_from(
            &json!({"enabled": true, "api_key": "file-secret"}),
            &path,
            &env,
        )
        .unwrap();
        assert_eq!(config.api_key, "env-secret");
        assert_eq!(config.api_key_source, "env");
        let cleared = save_config_from(
            &json!({"clear_api_key": true}),
            &path,
            &env,
        )
        .unwrap();
        assert_eq!(cleared.api_key, "env-secret");
        assert_eq!(cleared.api_key_source, "env");
        let raw: Value =
            serde_json::from_str(&fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(raw["api_key"], "");
    }

    #[test]
    fn validation_errors_do_not_modify_existing_config() {
        let temp = tempdir().unwrap();
        let path = temp.path().join("agent.json");
        let env = empty_env();
        save_config_from(
            &json!({"enabled": true, "api_key": "secret"}),
            &path,
            &env,
        )
        .unwrap();
        let before = fs::read_to_string(&path).unwrap();
        let cases = [
            (json!({"base_url": "ftp://example.com"}), "Base URL 必须是 http(s) 地址"),
            (json!({"base_url": "not-a-url"}), "Base URL 必须是 http(s) 地址"),
            (json!({"base_url": 123}), "base_url 必须是字符串"),
            (json!({"enabled": "true"}), "enabled 必须是布尔值"),
            (json!({"model": 5}), "model 必须是字符串"),
            (json!({"api_key": 5}), "api_key 必须是字符串"),
            (json!({"model": "x".repeat(201)}), "model 不能超过 200 个字符"),
            (json!({"api_key": "k".repeat(501)}), "api_key 过长"),
        ];
        for (updates, expected) in cases {
            let err = save_config_from(&updates, &path, &env).unwrap_err();
            assert!(err.contains(expected), "{err:?} did not contain {expected:?}");
            assert_eq!(fs::read_to_string(&path).unwrap(), before);
        }
    }

    #[test]
    fn clamp_and_normalize_helpers() {
        assert_eq!(clamp_int(Some(&json!(99)), 2, 40, 12), 40);
        assert_eq!(clamp_int(Some(&json!(1)), 2, 40, 12), 2);
        assert_eq!(clamp_int(Some(&json!("6")), 2, 40, 12), 6);
        assert_eq!(clamp_int(Some(&json!(6.9)), 2, 40, 12), 6);
        assert_eq!(clamp_int(Some(&json!(true)), 2, 40, 12), 2);
        assert_eq!(clamp_int(Some(&json!("abc")), 2, 40, 12), 12);
        assert_eq!(clamp_int(None, 2, 40, 12), 12);
        assert_eq!(clamp_int(Some(&json!(null)), 2, 40, 12), 12);
        assert_eq!(
            normalize_base_url("  https://example.com/v1/// ").unwrap(),
            "https://example.com/v1"
        );
        assert!(normalize_base_url("   ").is_err());
        assert!(normalize_base_url("ftp://example.com").is_err());
        assert!(normalize_base_url("http://").is_err());
    }

    #[test]
    fn corrupt_or_non_object_config_falls_back_without_rewriting() {
        let temp = tempdir().unwrap();
        let env = empty_env();
        for raw in [
            "{broken json",
            "[]",
            "\"text\"",
            "null",
            "{\"enabled\": \"yes\"}",
        ] {
            let path = temp.path().join(format!(
                "agent_{}.json",
                raw.len()
            ));
            fs::write(&path, raw).unwrap();
            let config = load_config_from(&path, &env);
            assert_eq!(fs::read_to_string(&path).unwrap(), raw);
            if raw == "{\"enabled\": \"yes\"}" {
                assert!(
                    config.enabled,
                    "Python bool(\"yes\") is truthy for non-empty strings"
                );
            } else {
                assert!(!config.enabled);
                assert_eq!(config.base_url, DEFAULT_BASE_URL);
                assert_eq!(config.model, "");
                assert_eq!(config.max_steps, DEFAULT_MAX_STEPS);
            }
        }
    }

    #[test]
    fn default_config_path_respects_env_and_expands_home() {
        let mut env = EnvMap::new();
        env.insert(
            "LUMBARLABEL_AGENT_CONFIG".to_string(),
            "/tmp/custom-agent.json".to_string(),
        );
        assert_eq!(
            default_config_path_with_env(Some(&env)),
            PathBuf::from("/tmp/custom-agent.json")
        );

        let mut env = EnvMap::new();
        env.insert(
            "LUMBARLABEL_CONFIG_DIR".to_string(),
            "/tmp/ll-config".to_string(),
        );
        assert_eq!(
            default_config_path_with_env(Some(&env)),
            PathBuf::from("/tmp/ll-config/agent.json")
        );

        let mut env = EnvMap::new();
        if cfg!(windows) {
            env.insert(
                "APPDATA".to_string(),
                "C:/Users/user/AppData/Roaming".to_string(),
            );
            env.insert("USERPROFILE".to_string(), "C:/Users/user".to_string());
            env.insert("HOME".to_string(), "C:/Users/user".to_string());
            assert_eq!(
                default_config_path_with_env(Some(&env)),
                PathBuf::from("C:/Users/user/AppData/Roaming/LumbarLabel/agent.json")
            );
        } else {
            env.insert("HOME".to_string(), "/home/user".to_string());
            assert_eq!(
                default_config_path_with_env(Some(&env)),
                PathBuf::from("/home/user/.config/lumbarlabel/agent.json")
            );
        }

        let mut env = EnvMap::new();
        if cfg!(windows) {
            env.insert("USERPROFILE".to_string(), "/home/user".to_string());
        }
        env.insert("HOME".to_string(), "/home/user".to_string());
        env.insert(
            "LUMBARLABEL_CONFIG_DIR".to_string(),
            "~/nested".to_string(),
        );
        assert_eq!(
            default_config_path_with_env(Some(&env)),
            PathBuf::from("/home/user/nested/agent.json")
        );
    }

    #[test]
    fn read_config_file_ignores_missing_and_broken_files() {
        let temp = tempdir().unwrap();
        let path = temp.path().join("missing.json");
        assert!(read_config_file(Some(&path)).is_empty());
        let bad = temp.path().join("bad.json");
        fs::write(&bad, "{broken").unwrap();
        assert!(read_config_file(Some(&bad)).is_empty());
        assert_eq!(fs::read_to_string(&bad).unwrap(), "{broken");
        let array = temp.path().join("array.json");
        fs::write(&array, "[1,2]").unwrap();
        assert!(read_config_file(Some(&array)).is_empty());
    }

    #[test]
    fn env_bool_handles_truthy_and_falsy_values() {
        let mut env = EnvMap::new();
        for (raw, expected) in [
            ("1", true),
            ("true", true),
            ("YES", true),
            (" on ", true),
            ("0", false),
            ("false", false),
            ("anything", false),
        ] {
            env.insert("FLAG".to_string(), raw.to_string());
            assert_eq!(
                env_bool_from("FLAG", None, Some(&env)),
                Some(expected),
                "raw={raw:?}"
            );
        }
        env.insert("FLAG".to_string(), "   ".to_string());
        assert_eq!(env_bool_from("FLAG", Some(true), Some(&env)), Some(true));
        assert_eq!(env_bool_from("MISSING", Some(false), Some(&env)), Some(false));
        assert_eq!(env_bool_from("MISSING", None, Some(&env)), None);
    }

    #[test]
    fn redact_secrets_removes_keys_and_headers_but_keeps_plain_english() {
        let text = redact_secrets(
            "Missing bearer token in header; Authorization: Bearer sk-secret-value",
            &["sk-secret-value"],
        );
        assert!(text.contains("Missing bearer token in header"), "{text}");
        assert!(!text.contains("sk-secret-value"), "{text}");
        assert_eq!(
            text,
            "Missing bearer token in header; Authorization: [REDACTED]"
        );

        let raw = redact_secrets(
            "invalid key sk-live-123 Authorization: Bearer sk-live-123",
            &["sk-live-123"],
        );
        assert!(!raw.contains("sk-live-123"), "{raw}");
        assert!(raw.contains("[REDACTED]"));
        assert!(!raw.to_lowercase().contains("bearer sk"));

        let header = redact_secrets(
            "authorization=Bearer abc.def; Bearer xyz",
            &[],
        );
        assert_eq!(header, "authorization=[REDACTED]; Bearer [REDACTED]");

        let noisy = redact_secrets("key=  sk-a  end", &["  sk-a  "]);
        assert_eq!(noisy, "key=  [REDACTED]  end");

        let unchanged = redact_secrets(
            "Bearer auth is not a credential",
            &[],
        );
        assert_eq!(unchanged, "Bearer auth is not a credential");
    }

    #[test]
    fn provider_error_preserves_message_and_status() {
        let err = ProviderError::new("模型服务认证失败");
        assert_eq!(err.to_string(), "模型服务认证失败");
        assert_eq!(err.status(), None);
        let err = ProviderError::with_status("bad request", Some(400));
        assert_eq!(err.to_string(), "bad request");
        assert_eq!(err.status(), Some(400));
    }
}
