use std::env;
use std::ffi::OsString;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use tauri::Manager;

const API_HOST: &str = "127.0.0.1";
const API_PORT: u16 = 8765;
const HEALTH_TIMEOUT: Duration = Duration::from_secs(10);

/// Holds the Python API sidecar child process, if this app instance spawned it.
struct SidecarState {
    child: Mutex<Option<Child>>,
}

/// Minimal HTTP/1.1 GET against the local API health endpoint using only std.
fn api_healthy(timeout: Duration) -> bool {
    let addr = SocketAddr::from(([127, 0, 0, 1], API_PORT));
    let mut stream = match TcpStream::connect_timeout(&addr, timeout) {
        Ok(stream) => stream,
        Err(_) => return false,
    };
    let _ = stream.set_read_timeout(Some(timeout));
    let _ = stream.set_write_timeout(Some(timeout));

    let request = format!(
        "GET /api/health HTTP/1.1\r\nHost: {}:{}\r\nAccept: application/json\r\nConnection: close\r\n\r\n",
        API_HOST, API_PORT
    );
    if stream.write_all(request.as_bytes()).is_err() {
        return false;
    }
    let _ = stream.flush();

    let mut buf = [0u8; 512];
    let n = match stream.read(&mut buf) {
        Ok(n) if n > 0 => n,
        _ => return false,
    };
    let response = String::from_utf8_lossy(&buf[..n]);
    let status_line = response.lines().next().unwrap_or_default();
    status_line.contains(" 200")
}

/// Locate the repository root containing `src/lumbarlabel`.
/// Order: LUMBARLABEL_REPO_ROOT, ancestors of the current exe, ancestors of cwd.
fn resolve_repo_root() -> Option<PathBuf> {
    if let Some(value) = env::var_os("LUMBARLABEL_REPO_ROOT") {
        if !value.is_empty() {
            let candidate = PathBuf::from(value);
            if candidate.join("src").join("lumbarlabel").is_dir() {
                return Some(candidate);
            }
        }
    }

    let mut starts: Vec<PathBuf> = Vec::new();
    if let Ok(exe) = env::current_exe() {
        if let Some(parent) = exe.parent() {
            starts.push(parent.to_path_buf());
        }
    }
    if let Ok(cwd) = env::current_dir() {
        starts.push(cwd);
    }

    for start in starts {
        let mut current: Option<&Path> = Some(start.as_path());
        while let Some(dir) = current {
            if dir.join("src").join("lumbarlabel").is_dir()
                && (dir.join("src-tauri").is_dir() || dir.join("pyproject.toml").is_file())
            {
                return Some(dir.to_path_buf());
            }
            current = dir.parent();
        }
    }
    None
}

/// Resolve the Python interpreter: LUMBARLABEL_PYTHON, project venv, active conda env,
/// the repo's known Anaconda env (Windows), then `python` / `python3` from PATH.
fn resolve_python(repo_root: &Path) -> OsString {
    if let Some(value) = env::var_os("LUMBARLABEL_PYTHON") {
        if !value.is_empty() {
            return value;
        }
    }

    let mut candidates: Vec<PathBuf> = vec![
        repo_root
            .join(".venv")
            .join("Scripts")
            .join("python.exe"),
        repo_root.join(".venv").join("bin").join("python"),
    ];
    if let Some(conda) = env::var_os("CONDA_PREFIX") {
        if !conda.is_empty() {
            let base = PathBuf::from(conda);
            candidates.push(base.join("python.exe"));
            candidates.push(base.join("bin").join("python"));
        }
    }
    candidates.push(PathBuf::from(
        r"D:\Anaconda3\envs\lumbarlabel\python.exe",
    ));

    for candidate in &candidates {
        if candidate.is_file() {
            return candidate.clone().into_os_string();
        }
    }

    #[cfg(windows)]
    {
        OsString::from("python")
    }
    #[cfg(not(windows))]
    {
        OsString::from("python3")
    }
}

fn resolve_data_root() -> OsString {
    match env::var_os("LUMBARLABEL_DATA_ROOT") {
        Some(value) if !value.is_empty() => value,
        _ => OsString::from("D:/lumber/data/raw"),
    }
}

fn build_pythonpath(repo_root: &Path) -> OsString {
    let src = repo_root.join("src");
    let mut parts = vec![src.clone()];
    if let Some(existing) = env::var_os("PYTHONPATH") {
        if !existing.is_empty() {
            parts.extend(env::split_paths(&existing));
        }
    }
    env::join_paths(parts).unwrap_or_else(|_| src.into_os_string())
}

fn spawn_sidecar(repo_root: &Path) -> Result<Child, String> {
    let python = resolve_python(repo_root);
    let data_root = resolve_data_root();

    let mut command = Command::new(&python);
    command
        .arg("-m")
        .arg("lumbarlabel.api")
        .arg("--host")
        .arg(API_HOST)
        .arg("--port")
        .arg(API_PORT.to_string())
        .arg("--data-root")
        .arg(&data_root)
        .current_dir(repo_root)
        .env("PYTHONPATH", build_pythonpath(repo_root))
        .env("PYTHONNOUSERSITE", "1")
        .env("PYTHONIOENCODING", "utf-8")
        .env("PYTHONUNBUFFERED", "1")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());

    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        command.creation_flags(CREATE_NO_WINDOW);
    }

    command.spawn().map_err(|err| {
        format!(
            "failed to spawn Python API sidecar ({}): {}",
            python.to_string_lossy(),
            err
        )
    })
}

fn forward_output<R: Read + Send + 'static>(reader: R, label: &'static str) {
    std::thread::spawn(move || {
        for line in BufReader::new(reader).lines().flatten() {
            eprintln!("[lumbarlabel][{label}] {line}");
        }
    });
}

/// Ensure the Python API sidecar is running. Reuses an existing healthy server,
/// otherwise spawns `python -m lumbarlabel.api` and polls `/api/health` up to 10s.
fn launch_sidecar() -> Option<Child> {
    if api_healthy(Duration::from_millis(300)) {
        eprintln!(
            "[lumbarlabel] API already running at http://{}:{}; reusing existing server",
            API_HOST, API_PORT
        );
        return None;
    }

    let Some(repo_root) = resolve_repo_root() else {
        eprintln!(
            "[lumbarlabel] could not locate repository root containing src/lumbarlabel; API sidecar not started"
        );
        return None;
    };

    match spawn_sidecar(&repo_root) {
        Ok(mut child) => {
            let python = resolve_python(&repo_root);
            eprintln!(
                "[lumbarlabel] spawned API sidecar (python={}, data_root={}, repo={}) on http://{}:{}",
                python.to_string_lossy(),
                resolve_data_root().to_string_lossy(),
                repo_root.display(),
                API_HOST,
                API_PORT
            );
            if let Some(stdout) = child.stdout.take() {
                forward_output(stdout, "api");
            }
            if let Some(stderr) = child.stderr.take() {
                forward_output(stderr, "api");
            }

            std::thread::spawn(|| {
                let deadline = Instant::now() + HEALTH_TIMEOUT;
                loop {
                    if api_healthy(Duration::from_millis(400)) {
                        eprintln!(
                            "[lumbarlabel] API health check OK at http://{}:{}",
                            API_HOST, API_PORT
                        );
                        break;
                    }
                    if Instant::now() >= deadline {
                        eprintln!(
                            "[lumbarlabel] API did not become healthy within {}s; the window stays open and the frontend will report API unavailable until it responds",
                            HEALTH_TIMEOUT.as_secs()
                        );
                        break;
                    }
                    std::thread::sleep(Duration::from_millis(250));
                }
            });

            Some(child)
        }
        Err(err) => {
            eprintln!("[lumbarlabel] {err}");
            None
        }
    }
}

fn stop_sidecar(app_handle: &tauri::AppHandle) {
    if let Some(state) = app_handle.try_state::<SidecarState>() {
        if let Ok(mut guard) = state.child.lock() {
            if let Some(mut child) = guard.take() {
                eprintln!("[lumbarlabel] stopping API sidecar");
                let _ = child.kill();
                let _ = child.wait();
            }
        }
    }
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    let app = tauri::Builder::default()
        .setup(|app| {
            let child = launch_sidecar();
            app.manage(SidecarState {
                child: Mutex::new(child),
            });
            Ok(())
        })
        .build(tauri::generate_context!())
        .expect("error while building LumbarLabel");

    app.run(|app_handle, event| match event {
        tauri::RunEvent::Exit | tauri::RunEvent::ExitRequested { .. } => {
            stop_sidecar(app_handle);
        }
        _ => {}
    });
}
