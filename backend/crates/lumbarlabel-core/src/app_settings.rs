//! Persistent application settings (currently the selected data directory).
//!
//! Mirrors ``src/lumbarlabel/core/app_settings.py``.

use std::collections::HashMap;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Component, Path, PathBuf};
use std::sync::Mutex;

use serde_json::{Map, Value};
use uuid::Uuid;

static SETTINGS_WRITE_LOCK: Mutex<()> = Mutex::new(());

/// Return the platform-native default config directory:
///
/// - Windows: `%APPDATA%\LumbarLabel`
/// - macOS: `~/Library/Application Support/LumbarLabel`
/// - Linux/other Unix: `$XDG_CONFIG_HOME/lumbarlabel` or `~/.config/lumbarlabel`
///
pub(crate) fn default_config_dir_with_env(
    env: Option<&HashMap<String, String>>,
) -> PathBuf {
    #[cfg(windows)]
    {
        if let Some(appdata) = env_value("APPDATA", env).filter(|v| !v.trim().is_empty()) {
            return PathBuf::from(appdata).join("LumbarLabel");
        }
        return home_dir_from(env)
            .join("AppData")
            .join("Roaming")
            .join("LumbarLabel");
    }
    #[cfg(target_os = "macos")]
    {
        return home_dir_from(env)
            .join("Library")
            .join("Application Support")
            .join("LumbarLabel");
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        if let Some(xdg) = env_value("XDG_CONFIG_HOME", env).filter(|v| !v.trim().is_empty()) {
            return PathBuf::from(xdg).join("lumbarlabel");
        }
        return home_dir_from(env)
            .join(".config")
            .join("lumbarlabel");
    }
    #[cfg(not(any(windows, unix)))]
    {
        let _ = env;
        home_dir().join(".lumbarlabel")
    }
}

/// Return the application configuration directory.
///
/// ``LUMBARLABEL_CONFIG_DIR`` takes precedence (with ``~`` expansion) just like
/// the Python implementation; otherwise the platform-native config directory is
/// used. The directory is not created here.
pub fn config_dir() -> PathBuf {
    if let Some(raw) = std::env::var_os("LUMBARLABEL_CONFIG_DIR") {
        let raw = raw.to_string_lossy();
        if !raw.trim().is_empty() {
            return expanduser_path(Path::new(raw.as_ref()));
        }
    }
    default_config_dir_with_env(None)
}

pub fn settings_path() -> PathBuf {
    config_dir().join("settings.json")
}

fn env_value(name: &str, env: Option<&HashMap<String, String>>) -> Option<String> {
    if let Some(map) = env {
        if let Some(value) = map.get(name) {
            return Some(value.clone());
        }
    }
    std::env::var_os(name).map(|value| value.to_string_lossy().into_owned())
}

/// Home directory matching ``pathlib.Path.home()`` / ``~`` expansion closely.
pub(crate) fn home_dir_from(env: Option<&HashMap<String, String>>) -> PathBuf {
    if cfg!(windows) {
        if let Some(profile) = env_value("USERPROFILE", env) {
            if !profile.is_empty() {
                return PathBuf::from(profile);
            }
        }
        if let (Some(drive), Some(path)) = (
            env_value("HOMEDRIVE", env),
            env_value("HOMEPATH", env),
        ) {
            if !drive.is_empty() && !path.is_empty() {
                return PathBuf::from(format!("{drive}{path}"));
            }
        }
        if let Some(home) = env_value("HOME", env) {
            if !home.is_empty() {
                return PathBuf::from(home);
            }
        }
        return PathBuf::new();
    }
    if let Some(home) = env_value("HOME", env) {
        if !home.is_empty() {
            return PathBuf::from(home);
        }
    }
    PathBuf::new()
}

pub(crate) fn home_dir() -> PathBuf {
    home_dir_from(None)
}

/// Expand a leading ``~`` or ``~/`` (``~\\`` on Windows).
pub(crate) fn expanduser_path(path: &Path) -> PathBuf {
    let text = path.to_string_lossy();
    if text == "~" {
        return home_dir();
    }
    let rest = if let Some(rest) = text.strip_prefix("~/") {
        Some(rest)
    } else if cfg!(windows) {
        text.strip_prefix("~\\")
    } else {
        None
    };
    if let Some(rest) = rest {
        return home_dir().join(rest);
    }
    path.to_path_buf()
}

fn normalize_lexical(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for component in path.components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir => {
                out.pop();
            }
            other => out.push(other.as_os_str()),
        }
    }
    out
}

fn strip_verbatim(path: PathBuf) -> PathBuf {
    #[cfg(windows)]
    {
        let text = path.to_string_lossy();
        if let Some(rest) = text.strip_prefix(r"\\?\UNC\") {
            return PathBuf::from(format!(r"\\{rest}"));
        }
        if let Some(rest) = text.strip_prefix(r"\\?\") {
            return PathBuf::from(rest);
        }
    }
    path
}

/// Resolve a path like ``Path.resolve()`` (expand ``~``, canonicalize existing
/// prefixes, normalize ``..`` / ``.`` and make it absolute).
pub(crate) fn resolve_path(path: &Path) -> PathBuf {
    let expanded = expanduser_path(path);
    if let Ok(canonical) = fs::canonicalize(&expanded) {
        return strip_verbatim(canonical);
    }
    let absolute = if expanded.is_absolute() {
        expanded
    } else {
        match std::env::current_dir() {
            Ok(cwd) => cwd.join(expanded),
            Err(_) => expanded,
        }
    };
    let normalized = normalize_lexical(&absolute);
    // Resolve symlinks in the existing prefix where possible.
    let mut suffix: Vec<std::ffi::OsString> = Vec::new();
    let mut cursor = normalized.clone();
    loop {
        if let Ok(canonical) = fs::canonicalize(&cursor) {
            let mut base = strip_verbatim(canonical);
            for piece in suffix.iter().rev() {
                base.push(piece);
            }
            return normalize_lexical(&base);
        }
        match cursor.file_name() {
            Some(name) => {
                suffix.push(name.to_os_string());
                if !cursor.pop() {
                    break;
                }
            }
            None => break,
        }
    }
    normalized
}

/// Atomic UTF-8 write: temp file in the destination directory, flush + fsync,
/// then replace.  Removes the temp file on any failure.
pub(crate) fn atomic_write_utf8(
    path: &Path,
    content: &str,
    dot_prefix: bool,
) -> Result<(), String> {
    let parent = path
        .parent()
        .ok_or_else(|| format!("无效的目标路径：{}", path.display()))?;
    fs::create_dir_all(parent)
        .map_err(|err| format!("无法创建目录 {}：{err}", parent.display()))?;
    let name = path
        .file_name()
        .map(|value| value.to_string_lossy().into_owned())
        .unwrap_or_else(|| "settings.json".to_string());
    let prefix = if dot_prefix { "." } else { "" };
    let temp_name = format!(
        "{prefix}{name}.{}.{}.tmp",
        std::process::id(),
        Uuid::new_v4().simple()
    );
    let temp_path = parent.join(temp_name);
    let result = (|| -> Result<(), std::io::Error> {
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&temp_path)?;
        file.write_all(content.as_bytes())?;
        file.flush()?;
        file.sync_all()?;
        drop(file);
        fs::rename(&temp_path, path)
    })();
    if let Err(err) = result {
        let _ = fs::remove_file(&temp_path);
        return Err(format!("无法写入文件 {}：{err}", path.display()));
    }
    Ok(())
}

/// Read the persisted data-root setting, if present and valid.
pub fn read_data_root_setting() -> Option<PathBuf> {
    let path = settings_path();
    let text = fs::read_to_string(&path).ok()?;
    let payload: Value = serde_json::from_str(&text).ok()?;
    let object = payload.as_object()?;
    let raw = object.get("data_root")?.as_str()?;
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    Some(expanduser_path(Path::new(trimmed)))
}

/// Persist ``data_root`` into ``settings.json`` without dropping other keys.
///
/// Returns the resolved target path.
pub fn write_data_root_setting<P: AsRef<Path>>(root: P) -> Result<PathBuf, String> {
    let target = resolve_path(&expanduser_path(root.as_ref()));
    let path = settings_path();
    let _guard = SETTINGS_WRITE_LOCK
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let mut payload = Map::new();
    if let Ok(text) = fs::read_to_string(&path) {
        if let Ok(Value::Object(existing)) = serde_json::from_str::<Value>(&text) {
            payload = existing;
        }
    }
    payload.insert(
        "data_root".to_string(),
        Value::String(target.to_string_lossy().into_owned()),
    );
    let content = serde_json::to_string_pretty(&Value::Object(payload))
        .map_err(|err| format!("无法序列化设置：{err}"))?;
    atomic_write_utf8(&path, &content, false)?;
    Ok(target)
}

/// Resolve the default data root: env override, persisted setting, then
/// ``~/Documents/LumbarLabel``.
pub fn default_data_root() -> PathBuf {
    default_data_root_from_env(None)
}

pub fn default_data_root_from_env(env: Option<&HashMap<String, String>>) -> PathBuf {
    if let Some(raw) = env_value("LUMBARLABEL_DATA_ROOT", env) {
        if !raw.is_empty() {
            return expanduser_path(Path::new(&raw));
        }
    }
    if let Some(persisted) = read_data_root_setting() {
        return persisted;
    }
    home_dir_from(env).join("Documents").join("LumbarLabel")
}

/// ISO-8601 local timestamp with second precision, matching
/// ``datetime.now().astimezone().isoformat(timespec="seconds")``.
pub(crate) fn now_iso() -> String {
    chrono::Local::now()
        .format("%Y-%m-%dT%H:%M:%S%:z")
        .to_string()
}

#[cfg(test)]
pub(crate) static ENV_TEST_LOCK: Mutex<()> = Mutex::new(());

#[cfg(test)]
pub(crate) struct EnvGuard {
    saved: Vec<(String, Option<std::ffi::OsString>)>,
}

#[cfg(test)]
impl EnvGuard {
    pub(crate) fn new() -> Self {
        Self { saved: Vec::new() }
    }

    pub(crate) fn set(&mut self, key: &str, value: &str) {
        if !self.saved.iter().any(|(name, _)| name == key) {
            self.saved
                .push((key.to_string(), std::env::var_os(key)));
        }
        std::env::set_var(key, value);
    }

    pub(crate) fn remove(&mut self, key: &str) {
        if !self.saved.iter().any(|(name, _)| name == key) {
            self.saved
                .push((key.to_string(), std::env::var_os(key)));
        }
        std::env::remove_var(key);
    }
}

#[cfg(test)]
impl Drop for EnvGuard {
    fn drop(&mut self) {
        for (key, value) in self.saved.drain(..).rev() {
            match value {
                Some(saved) => std::env::set_var(&key, saved),
                None => std::env::remove_var(&key),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    #[test]
    fn config_dir_uses_env_and_expands_home() {
        let _lock = ENV_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let mut env = EnvGuard::new();
        let temp = tempdir().unwrap();
        let configured = temp.path().join("cfg");
        env.set("LUMBARLABEL_CONFIG_DIR", &configured.to_string_lossy());
        assert_eq!(config_dir(), configured);
        assert_eq!(settings_path(), configured.join("settings.json"));
        assert!(!configured.exists(), "config_dir must not create directories");

        let mut env2 = EnvGuard::new();
        let home = temp.path().join("home");
        std::fs::create_dir_all(&home).unwrap();
        if cfg!(windows) {
            env2.set("USERPROFILE", &home.to_string_lossy());
        }
        env2.set("HOME", &home.to_string_lossy());
        env2.set("LUMBARLABEL_CONFIG_DIR", "~/nested-config");
        assert_eq!(config_dir(), home.join("nested-config"));
    }

    #[test]
    fn config_dir_empty_env_falls_back_to_platform_config_dir() {
        let _lock = ENV_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let temp = tempdir().unwrap();
        let home = temp.path().join("home");
        std::fs::create_dir_all(&home).unwrap();
        let mut env = EnvGuard::new();
        env.remove("LUMBARLABEL_CONFIG_DIR");
        env.remove("LUMBARLABEL_DATA_ROOT");
        if cfg!(windows) {
            let appdata = temp.path().join("AppData").join("Roaming");
            env.set("APPDATA", &appdata.to_string_lossy());
            env.set("USERPROFILE", &home.to_string_lossy());
            env.set("HOME", &home.to_string_lossy());
            assert_eq!(config_dir(), appdata.join("LumbarLabel"));
            assert!(!appdata.join("LumbarLabel").exists());
        } else {
            let xdg = temp.path().join("xdg-config");
            env.set("XDG_CONFIG_HOME", &xdg.to_string_lossy());
            env.set("HOME", &home.to_string_lossy());
            assert_eq!(config_dir(), xdg.join("lumbarlabel"));
            assert!(!xdg.join("lumbarlabel").exists());
        }
    }

    #[test]
    fn config_dir_falls_back_to_home_when_platform_env_missing() {
        let _lock = ENV_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let temp = tempdir().unwrap();
        let home = temp.path().join("home");
        std::fs::create_dir_all(&home).unwrap();
        let mut env = EnvGuard::new();
        env.remove("LUMBARLABEL_CONFIG_DIR");
        env.remove("LUMBARLABEL_DATA_ROOT");
        env.remove("APPDATA");
        env.remove("XDG_CONFIG_HOME");
        if cfg!(windows) {
            env.set("USERPROFILE", &home.to_string_lossy());
            env.set("HOME", &home.to_string_lossy());
            assert_eq!(
                config_dir(),
                home.join("AppData").join("Roaming").join("LumbarLabel")
            );
        } else {
            env.set("HOME", &home.to_string_lossy());
            assert_eq!(config_dir(), home.join(".config").join("lumbarlabel"));
        }
    }

    #[test]
    fn write_and_read_data_root_preserves_other_settings() {
        let _lock = ENV_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let temp = tempdir().unwrap();
        let config = temp.path().join("config");
        let mut env = EnvGuard::new();
        env.set("LUMBARLABEL_CONFIG_DIR", &config.to_string_lossy());
        env.remove("LUMBARLABEL_DATA_ROOT");
        std::fs::create_dir_all(&config).unwrap();
        let settings_file = config.join("settings.json");
        std::fs::write(&settings_file, r#"{"theme": "dark"}"#).unwrap();

        let target = temp.path().join("new-root");
        std::fs::create_dir_all(&target).unwrap();
        let written = write_data_root_setting(&target).unwrap();
        assert_eq!(written, resolve_path(&target));
        assert_eq!(read_data_root_setting(), Some(written.clone()));
        let saved: Value =
            serde_json::from_str(&std::fs::read_to_string(&settings_file).unwrap()).unwrap();
        assert_eq!(saved["theme"], "dark");
        assert_eq!(saved["data_root"], written.to_string_lossy().as_ref());
        let text = std::fs::read_to_string(&settings_file).unwrap();
        assert!(text.contains('\n'));
    }

    #[test]
    fn corrupt_or_non_object_settings_read_none_without_rewriting() {
        let _lock = ENV_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let temp = tempdir().unwrap();
        let config = temp.path().join("config");
        let mut env = EnvGuard::new();
        env.set("LUMBARLABEL_CONFIG_DIR", &config.to_string_lossy());
        std::fs::create_dir_all(&config).unwrap();
        let settings_file = config.join("settings.json");
        for raw in ["{broken", "[]", r#"{"data_root": "   "}"#, r#"{"data_root": 3}"#] {
            std::fs::write(&settings_file, raw).unwrap();
            assert_eq!(read_data_root_setting(), None);
            assert_eq!(std::fs::read_to_string(&settings_file).unwrap(), raw);
        }
    }

    #[test]
    fn default_data_root_env_persisted_and_fallback() {
        let _lock = ENV_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let temp = tempdir().unwrap();
        let config = temp.path().join("config");
        let home = temp.path().join("home");
        std::fs::create_dir_all(&home).unwrap();
        let mut env = EnvGuard::new();
        env.set("LUMBARLABEL_CONFIG_DIR", &config.to_string_lossy());
        if cfg!(windows) {
            env.set("USERPROFILE", &home.to_string_lossy());
        }
        env.set("HOME", &home.to_string_lossy());
        env.remove("LUMBARLABEL_DATA_ROOT");

        assert_eq!(
            default_data_root(),
            home.join("Documents").join("LumbarLabel")
        );

        let target = temp.path().join("selected");
        std::fs::create_dir_all(&target).unwrap();
        write_data_root_setting(&target).unwrap();
        assert_eq!(read_data_root_setting(), Some(resolve_path(&target)));
        assert_eq!(default_data_root(), resolve_path(&target));

        let override_root = temp.path().join("override");
        env.set("LUMBARLABEL_DATA_ROOT", &override_root.to_string_lossy());
        assert_eq!(default_data_root(), override_root);
    }
}
