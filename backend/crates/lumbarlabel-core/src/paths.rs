//! Path resolution helpers aligned with `mcp_data.resolve_subject` and the
//! data-root/symlink protections used by the Python core.

use std::env;
use std::ffi::OsString;
use std::fs;
use std::path::{Component, Path, PathBuf};

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum PathError {
    #[error("{0}")]
    NotFound(String),
    #[error("{0}")]
    Invalid(String),
    #[error("{0}")]
    OutsideRoot(String),
}

pub fn home_dir() -> PathBuf {
    if let Some(home) = env::var_os("HOME") {
        if !home.is_empty() {
            return PathBuf::from(home);
        }
    }
    if let Some(profile) = env::var_os("USERPROFILE") {
        if !profile.is_empty() {
            return PathBuf::from(profile);
        }
    }
    if let (Some(drive), Some(path)) = (env::var_os("HOMEDRIVE"), env::var_os("HOMEPATH")) {
        let mut joined = OsString::from(drive);
        joined.push(path);
        return PathBuf::from(joined);
    }
    PathBuf::from(".")
}

/// Emulate `Path(...).expanduser()` for the leading `~` / `~/` / `~\` forms.
pub fn expand_user(path: &Path) -> PathBuf {
    let text = path.to_string_lossy();
    if text == "~" {
        return home_dir();
    }
    if let Some(rest) = text.strip_prefix("~/").or_else(|| text.strip_prefix("~\\")) {
        return home_dir().join(rest);
    }
    path.to_path_buf()
}

fn strip_verbatim(path: PathBuf) -> PathBuf {
    #[cfg(windows)]
    {
        let text = path.as_os_str().to_string_lossy();
        if let Some(rest) = text.strip_prefix(r"\\?\UNC\") {
            return PathBuf::from(format!(r"\\{}", rest));
        }
        if let Some(rest) = text.strip_prefix(r"\\?\") {
            return PathBuf::from(rest);
        }
    }
    path
}

fn lexical_normalize(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for component in path.components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir => {
                if let Some(parent) = out.parent() {
                    if parent != out.as_path() {
                        out.pop();
                    }
                }
            }
            other => out.push(other.as_os_str()),
        }
    }
    out
}

/// Resolve an absolute/normalized path resembling `Path.resolve()`
/// (strict=False): existing symlinks/junctions are resolved; for a path that
/// does not exist yet, the deepest existing ancestor is resolved and the rest
/// is appended lexically.
pub fn resolve_path(path: &Path) -> PathBuf {
    if let Ok(canonical) = fs::canonicalize(path) {
        return strip_verbatim(canonical);
    }
    let absolute = if path.is_absolute() {
        path.to_path_buf()
    } else {
        match env::current_dir() {
            Ok(cwd) => cwd.join(path),
            Err(_) => path.to_path_buf(),
        }
    };
    let mut tail: Vec<OsString> = Vec::new();
    let mut current = absolute.clone();
    loop {
        if let Ok(canonical) = fs::canonicalize(&current) {
            let mut out = strip_verbatim(canonical);
            for part in tail.iter().rev() {
                out.push(part);
            }
            return lexical_normalize(&out);
        }
        match current.file_name() {
            Some(name) => {
                tail.push(name.to_os_string());
                if !current.pop() {
                    break;
                }
            }
            None => break,
        }
    }
    lexical_normalize(&absolute)
}

/// Resolve *candidate* and reject it if it escapes *root* (including through
/// symlinks/junctions).
pub fn ensure_within(root: &Path, candidate: &Path) -> Result<PathBuf, PathError> {
    let resolved_root = resolve_path(root);
    let resolved_candidate = resolve_path(candidate);
    if resolved_candidate == resolved_root
        || resolved_candidate.starts_with(&resolved_root)
    {
        Ok(resolved_candidate)
    } else {
        Err(PathError::OutsideRoot(format!(
            "path {} is outside {}",
            resolved_candidate.display(),
            resolved_root.display()
        )))
    }
}

pub fn default_data_root() -> PathBuf {
    crate::app_settings::default_data_root()
}

fn env_allow_any_path() -> bool {
    match env::var("LUMBARLABEL_ALLOW_ANY_PATH") {
        Ok(value) => matches!(
            value.to_ascii_lowercase().as_str(),
            "1" | "true" | "yes" | "on"
        ),
        Err(_) => false,
    }
}

/// Resolve a subject folder inside the data root.
///
/// * candidate must exist as a directory
/// * candidate must not be the data root itself
/// * candidate must be a direct child of the data root unless
///   `LUMBARLABEL_ALLOW_ANY_PATH=1`
pub fn resolve_subject<S: AsRef<Path>>(
    subject: S,
    data_root: Option<&Path>,
) -> Result<PathBuf, PathError> {
    let subject_path = subject.as_ref();
    let root = match data_root {
        Some(value) => expand_user(value),
        None => default_data_root(),
    };
    let root = resolve_path(&root);
    let raw = expand_user(subject_path);
    let candidate = if raw.is_absolute() {
        resolve_path(&raw)
    } else {
        resolve_path(&root.join(&raw))
    };
    if !candidate.is_dir() {
        return Err(PathError::NotFound(format!(
            "subject not found: {} (data_root={})",
            subject_path.display(),
            root.display()
        )));
    }
    if candidate == root {
        return Err(PathError::Invalid(
            "subject must be a subject folder inside the data root, not the data root itself"
                .to_string(),
        ));
    }
    if !env_allow_any_path() {
        if !candidate.starts_with(&root) {
            return Err(PathError::Invalid(format!(
                "subject must be inside data root {}: {}; set LUMBARLABEL_ALLOW_ANY_PATH=1 to allow other paths",
                root.display(),
                candidate.display()
            )));
        }
        if candidate.parent() != Some(root.as_path()) {
            return Err(PathError::Invalid(format!(
                "subject must be a direct child folder of data root {}: {}",
                root.display(),
                candidate.display()
            )));
        }
    }
    Ok(candidate)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn resolve_path_handles_missing_tail_and_parent_dirs() {
        let dir = tempfile::tempdir().unwrap();
        let root = resolve_path(dir.path());
        let nested = root.join("a").join("..").join("b");
        assert_eq!(resolve_path(&nested), root.join("b"));
    }

    #[test]
    fn ensure_within_rejects_traversal() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("root");
        fs::create_dir_all(&root).unwrap();
        assert!(ensure_within(&root, &root.join("child.json")).is_ok());
        assert!(ensure_within(&root, &dir.path().join("outside.json")).is_err());
    }

    #[test]
    fn resolve_subject_rules() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("data");
        let subject = root.join("S1");
        fs::create_dir_all(subject.join("high")).unwrap();
        let resolved_root = resolve_path(&root);
        let resolved_subject = resolve_subject("S1", Some(&root)).unwrap();
        assert_eq!(resolved_subject, resolve_path(&subject));
        assert_eq!(resolved_subject.parent(), Some(resolved_root.as_path()));

        let err = resolve_subject(".", Some(&root)).unwrap_err();
        assert!(err.to_string().contains("not the data root itself"));
        let err = resolve_subject("S1/high", Some(&root)).unwrap_err();
        assert!(err.to_string().contains("direct child"));
        let err = resolve_subject("missing", Some(&root)).unwrap_err();
        assert!(matches!(err, PathError::NotFound(_)));
    }
}
