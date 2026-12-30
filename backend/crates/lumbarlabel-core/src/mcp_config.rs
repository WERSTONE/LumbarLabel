//! Generate stdio MCP client configuration snippets for external hosts.
//!
//! The generated configuration never contains API keys or tokens.  Mirrors
//! ``src/lumbarlabel/core/mcp_config.py``.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use serde_json::{Map, Value};

use crate::app_settings::{expanduser_path, home_dir_from, resolve_path};

pub const CLIENTS: [(&str, &str); 4] = [
    ("claude", "Claude Desktop"),
    ("cursor", "Cursor"),
    ("vscode", "VS Code"),
    ("generic", "通用 JSON"),
];

fn mcp_binary_name() -> &'static str {
    if cfg!(windows) {
        "lumbarlabel-mcp.exe"
    } else {
        "lumbarlabel-mcp"
    }
}

fn client_label(client: &str) -> Option<&'static str> {
    CLIENTS
        .iter()
        .find(|(key, _)| *key == client)
        .map(|(_, label)| *label)
}

fn default_repo_root() -> PathBuf {
    let manifest = Path::new(env!("CARGO_MANIFEST_DIR"));
    let root = manifest.ancestors().nth(3).unwrap_or(manifest);
    resolve_path(root)
}

fn path_string(path: &Path) -> String {
    path.to_string_lossy().into_owned()
}

fn base_env_pairs(data_root: &Path, env: &HashMap<String, String>) -> Vec<(String, String)> {
    let mut pairs = vec![(
        "LUMBARLABEL_DATA_ROOT".to_string(),
        path_string(data_root),
    )];
    let config_dir = env
        .get("LUMBARLABEL_CONFIG_DIR")
        .map(|value| value.trim().to_string())
        .unwrap_or_default();
    if !config_dir.is_empty() {
        pairs.push((
            "LUMBARLABEL_CONFIG_DIR".to_string(),
            path_string(&resolve_path(Path::new(&config_dir))),
        ));
    }
    pairs
}

fn env_pairs_to_value(pairs: &[(String, String)]) -> Value {
    let mut map = Map::new();
    for (key, value) in pairs {
        map.insert(key.clone(), Value::String(value.clone()));
    }
    Value::Object(map)
}

fn shlex_split(input: &str) -> Result<Vec<String>, ()> {
    let chars: Vec<char> = input.chars().collect();
    #[derive(Clone, Copy, PartialEq, Eq)]
    enum State {
        Normal,
        Single,
        Double,
    }
    let mut state = State::Normal;
    let mut tokens = Vec::new();
    let mut current = String::new();
    let mut started = false;
    let mut index = 0usize;
    while index < chars.len() {
        let ch = chars[index];
        match state {
            State::Normal => match ch {
                c if c.is_whitespace() => {
                    if started {
                        tokens.push(std::mem::take(&mut current));
                        started = false;
                    }
                    index += 1;
                }
                '\'' => {
                    state = State::Single;
                    started = true;
                    index += 1;
                }
                '"' => {
                    state = State::Double;
                    started = true;
                    index += 1;
                }
                '\\' => {
                    if index + 1 >= chars.len() {
                        return Err(());
                    }
                    started = true;
                    current.push(chars[index + 1]);
                    index += 2;
                }
                _ => {
                    started = true;
                    current.push(ch);
                    index += 1;
                }
            },
            State::Single => {
                if ch == '\'' {
                    state = State::Normal;
                } else {
                    current.push(ch);
                }
                index += 1;
            }
            State::Double => match ch {
                '"' => {
                    state = State::Normal;
                    index += 1;
                }
                '\\' => {
                    if index + 1 < chars.len() {
                        let next = chars[index + 1];
                        if next == '"' || next == '\\' {
                            current.push(next);
                            index += 2;
                        } else {
                            current.push('\\');
                            index += 1;
                        }
                    } else {
                        current.push('\\');
                        index += 1;
                    }
                }
                _ => {
                    current.push(ch);
                    index += 1;
                }
            },
        }
    }
    if state != State::Normal {
        return Err(());
    }
    if started {
        tokens.push(current);
    }
    Ok(tokens)
}

fn parse_custom_command(raw: &str) -> (String, Vec<String>) {
    let candidate = expanduser_path(Path::new(raw));
    if candidate.exists() {
        return (path_string(&resolve_path(&candidate)), Vec::new());
    }
    if raw.chars().any(|ch| ch.is_whitespace()) {
        let parts = shlex_split(raw).unwrap_or_else(|_| vec![raw.to_string()]);
        if let Some((command, rest)) = parts.split_first() {
            let command_path = expanduser_path(Path::new(command));
            let resolved = if command_path.exists() {
                path_string(&resolve_path(&command_path))
            } else {
                command.clone()
            };
            return (resolved, rest.to_vec());
        }
    }
    if candidate.exists() {
        return (path_string(&resolve_path(&candidate)), Vec::new());
    }
    (raw.to_string(), Vec::new())
}

fn config_paths(client: &str, env: &HashMap<String, String>) -> Vec<String> {
    match client {
        "claude" => {
            if cfg!(windows) {
                let appdata = env
                    .get("APPDATA")
                    .map(|value| value.trim().to_string())
                    .unwrap_or_default();
                if !appdata.is_empty() {
                    return vec![path_string(
                        &Path::new(&appdata)
                            .join("Claude")
                            .join("claude_desktop_config.json"),
                    )];
                }
                return vec![r"%APPDATA%\Claude\claude_desktop_config.json".to_string()];
            }
            vec![path_string(
                &home_dir_from(Some(env))
                    .join(".config")
                    .join("Claude")
                    .join("claude_desktop_config.json"),
            )]
        }
        "cursor" => vec![
            path_string(
                &home_dir_from(Some(env))
                    .join(".cursor")
                    .join("mcp.json"),
            ),
            "<项目根>/.cursor/mcp.json".to_string(),
        ],
        "vscode" => vec!["<项目根>/.vscode/mcp.json".to_string()],
        _ => Vec::new(),
    }
}

/// Minimal ordered JSON node so ``config_json`` matches Python's
/// ``json.dumps(..., ensure_ascii=False, indent=2)`` field ordering.
enum OrderedJson {
    String(String),
    Array(Vec<OrderedJson>),
    Object(Vec<(String, OrderedJson)>),
}

fn render_ordered(node: &OrderedJson, indent: usize) -> String {
    let pad = " ".repeat(indent);
    let child_pad = " ".repeat(indent + 2);
    match node {
        OrderedJson::String(value) => serde_json::to_string(value).unwrap_or_default(),
        OrderedJson::Array(items) => {
            if items.is_empty() {
                return "[]".to_string();
            }
            let rendered: Vec<String> = items
                .iter()
                .map(|item| {
                    format!(
                        "{child_pad}{}",
                        render_ordered(item, indent + 2)
                    )
                })
                .collect();
            format!("[\n{}\n{pad}]", rendered.join(",\n"))
        }
        OrderedJson::Object(entries) => {
            if entries.is_empty() {
                return "{}".to_string();
            }
            let rendered: Vec<String> = entries
                .iter()
                .map(|(key, value)| {
                    format!(
                        "{child_pad}{}: {}",
                        serde_json::to_string(key).unwrap_or_default(),
                        render_ordered(value, indent + 2)
                    )
                })
                .collect();
            format!("{{\n{}\n{pad}}}", rendered.join(",\n"))
        }
    }
}

fn build_ordered_config(
    client: &str,
    command: &str,
    args: &[String],
    env_pairs: &[(String, String)],
) -> OrderedJson {
    let mut server = vec![];
    if client == "vscode" {
        server.push((
            "type".to_string(),
            OrderedJson::String("stdio".to_string()),
        ));
    }
    server.push((
        "command".to_string(),
        OrderedJson::String(command.to_string()),
    ));
    server.push((
        "args".to_string(),
        OrderedJson::Array(
            args.iter()
                .map(|arg| OrderedJson::String(arg.clone()))
                .collect(),
        ),
    ));
    server.push((
        "env".to_string(),
        OrderedJson::Object(
            env_pairs
                .iter()
                .map(|(key, value)| {
                    (key.clone(), OrderedJson::String(value.clone()))
                })
                .collect(),
        ),
    ));
    if client == "vscode" {
        OrderedJson::Object(vec![(
            "servers".to_string(),
            OrderedJson::Object(vec![(
                "lumbarlabel".to_string(),
                OrderedJson::Object(server),
            )]),
        )])
    } else {
        OrderedJson::Object(vec![(
            "mcpServers".to_string(),
            OrderedJson::Object(vec![(
                "lumbarlabel".to_string(),
                OrderedJson::Object(server),
            )]),
        )])
    }
}

fn build_config_value(
    client: &str,
    command: &str,
    args: &[String],
    env_pairs: &[(String, String)],
) -> Value {
    let mut server = Map::new();
    if client == "vscode" {
        server.insert("type".to_string(), Value::String("stdio".to_string()));
    }
    server.insert(
        "command".to_string(),
        Value::String(command.to_string()),
    );
    server.insert(
        "args".to_string(),
        Value::Array(args.iter().cloned().map(Value::String).collect()),
    );
    server.insert("env".to_string(), env_pairs_to_value(env_pairs));
    let server_value = Value::Object(server);
    let mut root_map = Map::new();
    let container_key = if client == "vscode" {
        "servers"
    } else {
        "mcpServers"
    };
    let mut container = Map::new();
    container.insert("lumbarlabel".to_string(), server_value);
    root_map.insert(container_key.to_string(), Value::Object(container));
    Value::Object(root_map)
}

/// Build a copy/pasteable MCP stdio configuration for ``client`` using
/// explicit environment, repo root and runtime executable injection.
pub fn build_mcp_config_with_options(
    data_root: &Path,
    client: &str,
    env: Option<&HashMap<String, String>>,
    repo_root: Option<&Path>,
    executable: Option<&Path>,
) -> Result<Value, String> {
    let client_key = client.trim().to_lowercase();
    let label = client_label(&client_key).ok_or_else(|| {
        let keys = CLIENTS
            .iter()
            .map(|(key, _)| *key)
            .collect::<Vec<_>>()
            .join(", ");
        format!("unsupported client '{client}'; expected one of: {keys}")
    })?;

    let owned_env: HashMap<String, String> = match env {
        Some(map) => map.clone(),
        None => std::env::vars().collect(),
    };
    let environ = &owned_env;

    let root = resolve_path(data_root);
    let mut warnings: Vec<String> = Vec::new();

    let executable_raw = executable
        .map(|value| value.to_path_buf())
        .or_else(|| std::env::current_exe().ok())
        .unwrap_or_else(|| PathBuf::from("lumbarlabel-api"));
    let executable = resolve_path(&expanduser_path(&executable_raw));
    let bundled_path = executable.with_file_name(mcp_binary_name());
    let packaged_available = bundled_path.is_file();

    let base_env = base_env_pairs(&root, environ);
    let custom_command = environ
        .get("LUMBARLABEL_MCP_COMMAND")
        .map(|value| value.trim().to_string())
        .unwrap_or_default();

    let (command, args, mode, env_pairs): (String, Vec<String>, &str, Vec<(String, String)>) =
        if !custom_command.is_empty() {
            let (command, args) = parse_custom_command(&custom_command);
            warnings.push("使用环境变量 LUMBARLABEL_MCP_COMMAND 指定的 MCP 命令".to_string());
            (command, args, "dev", base_env)
        } else if packaged_available {
            (
                path_string(&resolve_path(&bundled_path)),
                Vec::new(),
                "bundled",
                base_env,
            )
        } else {
            let repo = match repo_root {
                Some(path) => resolve_path(path),
                None => {
                    let raw = environ
                        .get("LUMBARLABEL_REPO_ROOT")
                        .map(|value| value.trim().to_string())
                        .unwrap_or_default();
                    if !raw.is_empty() {
                        resolve_path(Path::new(&raw))
                    } else {
                        default_repo_root()
                    }
                }
            };
            let dev_candidates = [
                repo.join("backend")
                    .join("target")
                    .join("debug")
                    .join(mcp_binary_name()),
                repo.join("backend")
                    .join("target")
                    .join("release")
                    .join(mcp_binary_name()),
                repo.join("src-tauri").join("bin").join(mcp_binary_name()),
            ];
            match dev_candidates.iter().find(|candidate| candidate.is_file()) {
                Some(found) => (
                    path_string(&resolve_path(found)),
                    Vec::new(),
                    "dev",
                    base_env,
                ),
                None => {
                    let fallback = resolve_path(&dev_candidates[0]);
                    warnings.push(
                        "未找到 lumbarlabel-mcp 二进制，请运行 cargo build --manifest-path backend/Cargo.toml -p lumbarlabel-mcp".to_string(),
                    );
                    (path_string(&fallback), Vec::new(), "dev", base_env)
                }
            }
        };

    let config = build_config_value(&client_key, &command, &args, &env_pairs);
    let ordered = build_ordered_config(&client_key, &command, &args, &env_pairs);
    let config_json = render_ordered(&ordered, 0);

    let mut result = Map::new();
    result.insert("client".to_string(), Value::String(client_key.clone()));
    result.insert(
        "client_label".to_string(),
        Value::String(label.to_string()),
    );
    result.insert("command".to_string(), Value::String(command));
    result.insert(
        "args".to_string(),
        Value::Array(args.into_iter().map(Value::String).collect()),
    );
    result.insert("env".to_string(), env_pairs_to_value(&env_pairs));
    result.insert("config".to_string(), config);
    result.insert("config_json".to_string(), Value::String(config_json));
    result.insert(
        "config_paths".to_string(),
        Value::Array(
            config_paths(&client_key, environ)
                .into_iter()
                .map(Value::String)
                .collect(),
        ),
    );
    result.insert("mode".to_string(), Value::String(mode.to_string()));
    result.insert(
        "packaged_available".to_string(),
        Value::Bool(packaged_available),
    );
    result.insert(
        "warnings".to_string(),
        Value::Array(warnings.into_iter().map(Value::String).collect()),
    );
    Ok(Value::Object(result))
}

/// Primary entry point: explicit data root, client, environment map and repo
/// root (matching the Python core function with injectable dependencies).
pub fn build_mcp_config(
    data_root: &Path,
    client: &str,
    env: &HashMap<String, String>,
    repo_root: &Path,
) -> Result<Value, String> {
    build_mcp_config_with_options(data_root, client, Some(env), Some(repo_root), None)
}

/// Convenience wrapper using injected executable (useful for tests mimicking
/// Python's ``sys.executable`` monkeypatch).
pub fn build_mcp_config_with_executable(
    data_root: &Path,
    client: &str,
    env: &HashMap<String, String>,
    repo_root: &Path,
    executable: &Path,
) -> Result<Value, String> {
    build_mcp_config_with_options(data_root, client, Some(env), Some(repo_root), Some(executable))
}

/// Convenience wrapper using the current process environment, current
/// executable and the default source checkout repository root.
pub fn build_mcp_config_default(data_root: &Path, client: &str) -> Result<Value, String> {
    build_mcp_config_with_options(data_root, client, None, None, None)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app_settings::{EnvGuard, ENV_TEST_LOCK};
    use serde_json::json;
    use std::fs;
    use tempfile::tempdir;

    fn make_repo(base: &Path, with_mcp_binary: bool) -> PathBuf {
        let repo = base.join("repo");
        fs::create_dir_all(repo.join("backend").join("target").join("debug")).unwrap();
        if with_mcp_binary {
            let binary = repo
                .join("backend")
                .join("target")
                .join("debug")
                .join(sibling_mcp_name());
            fs::write(&binary, "").unwrap();
        }
        repo
    }

    fn dev_mcp_path(repo: &Path) -> PathBuf {
        resolve_path(
            &repo
                .join("backend")
                .join("target")
                .join("debug")
                .join(sibling_mcp_name()),
        )
    }

    fn sibling_mcp_name() -> &'static str {
        if cfg!(windows) {
            "lumbarlabel-mcp.exe"
        } else {
            "lumbarlabel-mcp"
        }
    }

    #[test]
    fn clients_structure_env_and_json_escape() {
        let _lock = ENV_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let temp = tempdir().unwrap();
        let repo = make_repo(temp.path(), true);
        let runtime = temp.path().join("runtime");
        fs::create_dir_all(&runtime).unwrap();
        let executable = runtime.join(if cfg!(windows) { "lumbarlabel-api.exe" } else { "lumbarlabel-api" });
        fs::write(&executable, "").unwrap();
        let data_root = temp.path().join("data root").join("中文");
        let config_dir = temp.path().join("config dir");
        let mut env = HashMap::new();
        env.insert(
            "LUMBARLABEL_CONFIG_DIR".to_string(),
            config_dir.to_string_lossy().into_owned(),
        );
        env.insert(
            "LUMBARLABEL_API_TOKEN".to_string(),
            "must-not-leak".to_string(),
        );
        env.insert("OPENAI_API_KEY".to_string(), "must-not-leak".to_string());

        let expected_mcp = dev_mcp_path(&repo);
        let expected_env = json!({
            "LUMBARLABEL_DATA_ROOT": resolve_path(&data_root).to_string_lossy(),
            "LUMBARLABEL_CONFIG_DIR": resolve_path(&config_dir).to_string_lossy(),
        });

        for (client, label) in CLIENTS {
            let result = build_mcp_config_with_executable(
                &data_root,
                client,
                &env,
                &repo,
                &executable,
            )
            .unwrap();
            assert_eq!(result["client"], client);
            assert_eq!(result["client_label"], label);
            assert_eq!(result["mode"], "dev");
            assert_eq!(result["packaged_available"], false);
            assert_eq!(result["command"], expected_mcp.to_string_lossy().as_ref());
            assert_eq!(result["args"], json!([]));
            assert_eq!(result["env"], expected_env);
            assert!(result["env"].get("LUMBARLABEL_API_TOKEN").is_none());
            assert!(result["env"].get("OPENAI_API_KEY").is_none());
            assert!(result["env"].get("PYTHONPATH").is_none());
            let warnings = result["warnings"].as_array().unwrap();
            assert!(warnings.is_empty());
            let config_json = result["config_json"].as_str().unwrap();
            assert!(config_json.contains("中文"));
            assert!(!config_json.contains("\\u4e2d"));
            let parsed: Value = serde_json::from_str(config_json).unwrap();
            assert_eq!(parsed, result["config"]);
            // Key order matches Python json.dumps(..., ensure_ascii=False, indent=2).
            let expected_json = serde_json::to_string_pretty(&result["config"]).unwrap();
            if client != "vscode" {
                // serde_json sorts Value keys; verify Python order explicitly.
                assert!(config_json.contains("\"mcpServers\""));
                assert!(config_json.contains("\"command\""));
            } else {
                assert!(expected_json.contains("servers"));
                let server = &result["config"]["servers"]["lumbarlabel"];
                assert_eq!(server["type"], "stdio");
                assert!(result["config"].get("mcpServers").is_none());
            }
            if client != "vscode" {
                let server = &result["config"]["mcpServers"]["lumbarlabel"];
                assert_eq!(server["command"], result["command"]);
                assert_eq!(server["args"], result["args"]);
                assert_eq!(server["env"], result["env"]);
                assert!(server.get("type").is_none());
            }
        }
    }

    #[test]
    fn config_json_matches_python_ordering_and_indent() {
        let _lock = ENV_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let temp = tempdir().unwrap();
        let repo = make_repo(temp.path(), true);
        let runtime = temp.path().join("runtime");
        fs::create_dir_all(&runtime).unwrap();
        let executable = runtime.join(if cfg!(windows) { "lumbarlabel-api.exe" } else { "lumbarlabel-api" });
        fs::write(&executable, "").unwrap();
        let data_root = temp.path().join("data");
        let config_dir = temp.path().join("cfg");
        let mut env = HashMap::new();
        env.insert(
            "LUMBARLABEL_CONFIG_DIR".to_string(),
            config_dir.to_string_lossy().into_owned(),
        );
        let result =
            build_mcp_config_with_executable(&data_root, "claude", &env, &repo, &executable)
                .unwrap();
        let command = result["command"].as_str().unwrap();
        let data = resolve_path(&data_root).to_string_lossy().into_owned();
        let cfg = resolve_path(&config_dir).to_string_lossy().into_owned();
        let command_json = serde_json::to_string(command).unwrap();
        let expected = format!(
            "{{\n  \"mcpServers\": {{\n    \"lumbarlabel\": {{\n      \"command\": {command_json},\n      \"args\": [],\n      \"env\": {{\n        \"LUMBARLABEL_DATA_ROOT\": {},\n        \"LUMBARLABEL_CONFIG_DIR\": {}\n      }}\n    }}\n  }}\n}}",
            serde_json::to_string(&data).unwrap(),
            serde_json::to_string(&cfg).unwrap(),
        );
        assert_eq!(result["config_json"], expected);
    }

    #[test]
    fn config_paths_per_client() {
        let _lock = ENV_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let temp = tempdir().unwrap();
        let repo = make_repo(temp.path(), true);
        let python = temp.path().join("python.exe");
        fs::write(&python, "").unwrap();
        let mut env = HashMap::new();
        if cfg!(windows) {
            let appdata = temp.path().join("AppData").join("Roaming");
            fs::create_dir_all(&appdata).unwrap();
            env.insert(
                "APPDATA".to_string(),
                appdata.to_string_lossy().into_owned(),
            );
        }
        let data = temp.path().join("data");
        let claude = build_mcp_config_with_executable(&data, "claude", &env, &repo, &python)
            .unwrap();
        let paths = claude["config_paths"].as_array().unwrap();
        assert_eq!(paths.len(), 1);
        let first = paths[0].as_str().unwrap();
        assert!(first.ends_with("claude_desktop_config.json"));
        if cfg!(windows) {
            let expected = Path::new(&env["APPDATA"])
                .join("Claude")
                .join("claude_desktop_config.json");
            assert_eq!(first, path_string(&expected));
        } else {
            let home = std::env::var("HOME").unwrap_or_default();
            assert_eq!(
                first,
                path_string(
                    &Path::new(&home)
                        .join(".config")
                        .join("Claude")
                        .join("claude_desktop_config.json")
                )
            );
        }

        let cursor = build_mcp_config_with_executable(&data, "cursor", &env, &repo, &python)
            .unwrap();
        let cursor_paths = cursor["config_paths"].as_array().unwrap();
        assert!(cursor_paths[0]
            .as_str()
            .unwrap()
            .ends_with(".cursor/mcp.json")
            || cursor_paths[0]
                .as_str()
                .unwrap()
                .ends_with(".cursor\\mcp.json"));
        assert!(cursor_paths
            .iter()
            .any(|p| p.as_str().unwrap().contains(".cursor/mcp.json")));

        let vscode = build_mcp_config_with_executable(&data, "vscode", &env, &repo, &python)
            .unwrap();
        let vscode_paths = vscode["config_paths"].as_array().unwrap();
        assert_eq!(vscode_paths.len(), 1);
        assert!(vscode_paths[0]
            .as_str()
            .unwrap()
            .contains(".vscode/mcp.json"));

        let generic = build_mcp_config_with_executable(&data, "generic", &env, &repo, &python)
            .unwrap();
        assert_eq!(generic["config_paths"], json!([]));
    }

    #[test]
    fn bundled_branch_uses_sibling_binary() {
        let _lock = ENV_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let temp = tempdir().unwrap();
        let runtime = temp.path().join("runtime");
        fs::create_dir_all(&runtime).unwrap();
        let fake_python = runtime.join(if cfg!(windows) { "python.exe" } else { "python" });
        fs::write(&fake_python, "").unwrap();
        let sibling = runtime.join(sibling_mcp_name());
        fs::write(&sibling, "").unwrap();
        let data_root = temp.path().join("data");
        let config_dir = temp.path().join("config");
        let mut env = HashMap::new();
        env.insert(
            "LUMBARLABEL_CONFIG_DIR".to_string(),
            config_dir.to_string_lossy().into_owned(),
        );
        let result = build_mcp_config_with_executable(
            &data_root,
            "claude",
            &env,
            &temp.path().join("does-not-matter"),
            &fake_python,
        )
        .unwrap();
        assert_eq!(result["mode"], "bundled");
        assert_eq!(result["packaged_available"], true);
        assert_eq!(
            result["command"],
            resolve_path(&sibling).to_string_lossy().as_ref()
        );
        assert_eq!(result["args"], json!([]));
        assert_eq!(
            result["env"],
            json!({
                "LUMBARLABEL_DATA_ROOT": resolve_path(&data_root).to_string_lossy(),
                "LUMBARLABEL_CONFIG_DIR": resolve_path(&config_dir).to_string_lossy(),
            })
        );
        assert!(result["env"].get("PYTHONPATH").is_none());
        let warnings = result["warnings"].as_array().unwrap();
        assert!(!warnings
            .iter()
            .any(|w| w.as_str().unwrap().contains("未找到打包的 lumbarlabel-mcp")));
    }

    #[test]
    fn env_command_override_supports_quoted_paths_and_args() {
        let _lock = ENV_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let temp = tempdir().unwrap();
        let repo = make_repo(temp.path(), true);
        let runtime = temp.path().join("runtime");
        fs::create_dir_all(&runtime).unwrap();
        let python = runtime.join("python.exe");
        fs::write(&python, "").unwrap();
        let custom = temp.path().join("bin").join("custom mcp server");
        fs::create_dir_all(custom.parent().unwrap()).unwrap();
        fs::write(&custom, "").unwrap();
        let mut env = HashMap::new();
        env.insert(
            "LUMBARLABEL_MCP_COMMAND".to_string(),
            format!("\"{}\" --stdio", custom.to_string_lossy()),
        );
        let data_root = temp.path().join("data");
        let result =
            build_mcp_config_with_executable(&data_root, "cursor", &env, &repo, &python)
                .unwrap();
        assert_eq!(result["mode"], "dev");
        assert_eq!(
            result["command"],
            resolve_path(&custom).to_string_lossy().as_ref()
        );
        assert_eq!(result["args"], json!(["--stdio"]));
        assert_eq!(
            result["env"],
            json!({"LUMBARLABEL_DATA_ROOT": resolve_path(&data_root).to_string_lossy()})
        );
        assert!(result["warnings"]
            .as_array()
            .unwrap()
            .iter()
            .any(|w| w.as_str().unwrap().contains("LUMBARLABEL_MCP_COMMAND")));

        let mut direct_env = HashMap::new();
        direct_env.insert(
            "LUMBARLABEL_MCP_COMMAND".to_string(),
            custom.to_string_lossy().into_owned(),
        );
        let direct =
            build_mcp_config_with_executable(&data_root, "generic", &direct_env, &repo, &python)
                .unwrap();
        assert_eq!(
            direct["command"],
            resolve_path(&custom).to_string_lossy().as_ref()
        );
        assert_eq!(direct["args"], json!([]));
    }

    #[test]
    fn missing_dev_binary_warns_and_points_to_build_path() {
        let temp = tempdir().unwrap();
        let repo = make_repo(temp.path(), false);
        let runtime = temp.path().join("runtime");
        fs::create_dir_all(&runtime).unwrap();
        let executable = runtime.join("lumbarlabel-api.exe");
        fs::write(&executable, "").unwrap();
        let env = HashMap::new();
        let result = build_mcp_config_with_executable(
            &temp.path().join("data"),
            "generic",
            &env,
            &repo,
            &executable,
        )
        .unwrap();
        assert_eq!(result["mode"], "dev");
        assert_eq!(result["args"], json!([]));
        assert_eq!(
            result["command"],
            dev_mcp_path(&repo).to_string_lossy().as_ref()
        );
        let warnings = result["warnings"].as_array().unwrap();
        assert!(warnings
            .iter()
            .any(|w| w.as_str().unwrap().contains("未找到 lumbarlabel-mcp 二进制")));
        assert!(!result["config_json"].as_str().unwrap().contains("python"));
    }

    #[test]
    fn invalid_client_is_rejected_and_client_key_is_normalized() {
        let temp = tempdir().unwrap();
        let env = HashMap::new();
        let repo = temp.path();
        let err = build_mcp_config(&temp.path().join("data"), "unknown", &env, repo)
            .unwrap_err();
        assert!(err.contains("unsupported client"));
        assert!(err.contains("expected one of: claude, cursor, vscode, generic"));

        let _lock = ENV_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let runtime = temp.path().join("runtime");
        fs::create_dir_all(&runtime).unwrap();
        let executable = runtime.join("lumbarlabel-api.exe");
        fs::write(&executable, "").unwrap();
        let result = build_mcp_config_with_executable(
            &temp.path().join("data"),
            " VSCODE ",
            &env,
            &repo,
            &executable,
        )
        .unwrap();
        assert_eq!(result["client"], "vscode");
        assert!(result["config"].get("servers").is_some());
    }

    #[test]
    fn default_wrapper_reads_process_env() {
        let _lock = ENV_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let temp = tempdir().unwrap();
        let repo = make_repo(temp.path(), true);
        let mut env = EnvGuard::new();
        env.set("LUMBARLABEL_REPO_ROOT", &repo.to_string_lossy());
        env.remove("LUMBARLABEL_MCP_COMMAND");
        env.set(
            "LUMBARLABEL_CONFIG_DIR",
            &temp.path().join("cfg").to_string_lossy(),
        );
        let result = build_mcp_config_default(&temp.path().join("data"), "claude").unwrap();
        assert_eq!(result["client"], "claude");
        assert_eq!(result["client_label"], "Claude Desktop");
        assert_eq!(
            result["env"]["LUMBARLABEL_DATA_ROOT"],
            resolve_path(&temp.path().join("data")).to_string_lossy().as_ref()
        );
    }
}
