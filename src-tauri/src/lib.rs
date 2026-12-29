use std::env;
use std::ffi::OsString;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{Ipv4Addr, SocketAddr, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use tauri::Manager;

const API_HOST: &str = "127.0.0.1";
const PREFERRED_API_PORT: u16 = 8765;
const API_PORT_SEARCH_LIMIT: u16 = 50;
const HEALTH_TIMEOUT: Duration = Duration::from_secs(25);
const SIDECAR_ENV: &str = "LUMBARLABEL_API_SIDECAR";

/// Per-launch API connection details exposed to the frontend via `get_api_config`.
/// `token` is never logged.
#[derive(Clone, serde::Serialize)]
struct ApiConfig {
    api_base: String,
    token: String,
}

#[tauri::command]
fn get_api_config(state: tauri::State<'_, ApiConfig>) -> ApiConfig {
    state.inner().clone()
}

/// Generate a 64-character lowercase hex token (32 bytes from the OS RNG).
fn generate_api_token() -> Result<String, String> {
    let mut bytes = [0u8; 32];
    getrandom::fill(&mut bytes).map_err(|err| format!("OS random generator failed: {err}"))?;
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut token = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        token.push(HEX[(byte >> 4) as usize] as char);
        token.push(HEX[(byte & 0x0f) as usize] as char);
    }
    Ok(token)
}

/// A loopback port is free when nothing answers on it and the OS lets us bind it.
fn port_is_free(port: u16) -> bool {
    let addr = SocketAddr::from(([127, 0, 0, 1], port));
    if TcpStream::connect_timeout(&addr, Duration::from_millis(150)).is_ok() {
        return false;
    }
    TcpListener::bind((Ipv4Addr::LOCALHOST, port)).is_ok()
}

/// Prefer 8765, otherwise try the next sequential ports and finally an OS-assigned
/// ephemeral loopback port. We always spawn our own sidecar (never reuse a server).
fn choose_free_port() -> Option<u16> {
    for port in PREFERRED_API_PORT..=(PREFERRED_API_PORT + API_PORT_SEARCH_LIMIT) {
        if port_is_free(port) {
            return Some(port);
        }
    }
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).ok()?;
    let port = listener.local_addr().ok()?.port();
    drop(listener);
    Some(port)
}

/// Windows Job Object with KILL_ON_JOB_CLOSE so the PyInstaller onefile
/// bootloader *and* its child server process are terminated when the app exits
/// (even on forced termination). Without this, killing the bootloader can leave
/// the onefile child alive holding port 8765.
#[cfg(windows)]
mod job {
    use std::io;
    use windows_sys::Win32::Foundation::{CloseHandle, HANDLE};
    use windows_sys::Win32::System::JobObjects::{
        AssignProcessToJobObject, CreateJobObjectW, JobObjectExtendedLimitInformation,
        SetInformationJobObject, TerminateJobObject, JOBOBJECT_EXTENDED_LIMIT_INFORMATION,
        JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
    };

    pub struct JobObject {
        handle: HANDLE,
    }

    // HANDLE is a kernel object handle; Win32 calls are thread-safe.
    unsafe impl Send for JobObject {}
    unsafe impl Sync for JobObject {}

    impl JobObject {
        pub fn create_kill_on_close() -> io::Result<Self> {
            let handle = unsafe { CreateJobObjectW(std::ptr::null(), std::ptr::null()) };
            if handle.is_null() {
                return Err(io::Error::last_os_error());
            }
            let job = JobObject { handle };
            let mut info = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
            info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
            let ok = unsafe {
                SetInformationJobObject(
                    job.handle,
                    JobObjectExtendedLimitInformation,
                    &info as *const _ as *const core::ffi::c_void,
                    std::mem::size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
                )
            };
            if ok == 0 {
                return Err(io::Error::last_os_error());
            }
            Ok(job)
        }

        pub fn assign_process(&self, process: HANDLE) -> io::Result<()> {
            let ok = unsafe { AssignProcessToJobObject(self.handle, process) };
            if ok == 0 {
                Err(io::Error::last_os_error())
            } else {
                Ok(())
            }
        }

        pub fn terminate(&self, exit_code: u32) {
            unsafe {
                TerminateJobObject(self.handle, exit_code);
            }
        }
    }

    impl Drop for JobObject {
        fn drop(&mut self) {
            if !self.handle.is_null() {
                unsafe {
                    CloseHandle(self.handle);
                }
            }
        }
    }
}

/// Spawned API sidecar process plus its Windows job object (if available).
struct SidecarProcess {
    child: Child,
    #[cfg(windows)]
    job: Option<job::JobObject>,
}

impl SidecarProcess {
    fn new(child: Child) -> Self {
        #[cfg(windows)]
        let job = {
            use std::os::windows::io::AsRawHandle;
            match job::JobObject::create_kill_on_close() {
                Ok(job) => match job.assign_process(child.as_raw_handle()) {
                    Ok(()) => Some(job),
                    Err(err) => {
                        eprintln!(
                            "[lumbarlabel] warning: could not assign API sidecar to job object: {err}"
                        );
                        None
                    }
                },
                Err(err) => {
                    eprintln!("[lumbarlabel] warning: could not create job object: {err}");
                    None
                }
            }
        };
        SidecarProcess {
            child,
            #[cfg(windows)]
            job,
        }
    }

    fn kill(&mut self) {
        #[cfg(windows)]
        let terminated_by_job = if let Some(job) = &self.job {
            job.terminate(1);
            true
        } else {
            false
        };
        #[cfg(windows)]
        if !terminated_by_job {
            // Fallback when job assignment failed: kill the whole process tree.
            // Needed for PyInstaller onefile whose server runs in a child process.
            use std::os::windows::process::CommandExt;
            let mut command = Command::new("taskkill");
            command
                .arg("/PID")
                .arg(self.child.id().to_string())
                .arg("/T")
                .arg("/F")
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null());
            command.creation_flags(0x0800_0000);
            let _ = command.status();
        }
        #[cfg(unix)]
        {
            // The child was started as a process-group leader. Signal the whole
            // group so PyInstaller onefile's server child exits with it.
            if let Ok(pid) = i32::try_from(self.child.id()) {
                unsafe {
                    libc::kill(-pid, libc::SIGTERM);
                }
                let deadline = Instant::now() + Duration::from_millis(1200);
                while Instant::now() < deadline {
                    if matches!(self.child.try_wait(), Ok(Some(_))) {
                        break;
                    }
                    std::thread::sleep(Duration::from_millis(40));
                }
                unsafe {
                    libc::kill(-pid, libc::SIGKILL);
                }
            }
        }
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// Holds the API sidecar process, if this app instance spawned it.
struct SidecarState {
    process: Mutex<Option<SidecarProcess>>,
}

/// How the local API sidecar will be launched.
enum Sidecar {
    /// Standalone PyInstaller executable (explicit env path or bundled Tauri resource).
    Bundled { exe: PathBuf },
    /// Development fallback: `<repo>/.venv` Python running `-m lumbarlabel.api`.
    Python { repo_root: PathBuf, python: OsString },
}

impl Sidecar {
    fn describe(&self) -> String {
        match self {
            Sidecar::Bundled { exe } => format!("bundled exe={}", exe.display()),
            Sidecar::Python { repo_root, python } => format!(
                "python={} -m lumbarlabel.api (repo={})",
                python.to_string_lossy(),
                repo_root.display()
            ),
        }
    }
}

/// Minimal HTTP/1.1 GET against the local API health endpoint using only std.
/// `/api/health` is unauthenticated so the probe does not need the token.
fn api_healthy(port: u16, timeout: Duration) -> bool {
    let addr = SocketAddr::from(([127, 0, 0, 1], port));
    let mut stream = match TcpStream::connect_timeout(&addr, timeout) {
        Ok(stream) => stream,
        Err(_) => return false,
    };
    let _ = stream.set_read_timeout(Some(timeout));
    let _ = stream.set_write_timeout(Some(timeout));

    let request = format!(
        "GET /api/health HTTP/1.1\r\nHost: {}:{}\r\nAccept: application/json\r\nConnection: close\r\n\r\n",
        API_HOST, port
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

/// Locate the repository root containing `src/lumbarlabel` (dev fallback only).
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

/// Resolve the dev Python interpreter: LUMBARLABEL_PYTHON, then the uv-managed
/// repo `.venv` (create it with `uv sync`), then `python` / `python3` from PATH.
fn resolve_python(repo_root: &Path) -> OsString {
    if let Some(value) = env::var_os("LUMBARLABEL_PYTHON") {
        if !value.is_empty() {
            return value;
        }
    }

    let candidates: Vec<PathBuf> = vec![
        repo_root
            .join(".venv")
            .join("Scripts")
            .join("python.exe"),
        repo_root.join(".venv").join("bin").join("python"),
    ];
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

fn home_dir() -> Option<PathBuf> {
    #[cfg(windows)]
    {
        if let Some(value) = env::var_os("USERPROFILE") {
            if !value.is_empty() {
                return Some(PathBuf::from(value));
            }
        }
        match (env::var_os("HOMEDRIVE"), env::var_os("HOMEPATH")) {
            (Some(drive), Some(path)) if !drive.is_empty() && !path.is_empty() => {
                let mut joined = OsString::from(drive);
                joined.push(path);
                Some(PathBuf::from(joined))
            }
            _ => None,
        }
    }
    #[cfg(not(windows))]
    {
        env::var_os("HOME")
            .filter(|value| !value.is_empty())
            .map(PathBuf::from)
    }
}

fn default_data_root() -> PathBuf {
    home_dir()
        .map(|home| home.join("Documents").join("LumbarLabel"))
        .unwrap_or_else(|| PathBuf::from("LumbarLabelData"))
}

fn settings_file_path() -> Option<PathBuf> {
    if let Some(dir) = env::var_os("LUMBARLABEL_CONFIG_DIR") {
        if !dir.is_empty() {
            return Some(PathBuf::from(dir).join("settings.json"));
        }
    }
    home_dir().map(|home| home.join(".lumbarlabel").join("settings.json"))
}

fn persisted_data_root() -> Option<PathBuf> {
    let path = settings_file_path()?;
    let text = std::fs::read_to_string(path).ok()?;
    let value: serde_json::Value = serde_json::from_str(&text).ok()?;
    let raw = value.get("data_root")?.as_str()?.trim();
    if raw.is_empty() {
        None
    } else {
        Some(PathBuf::from(raw))
    }
}

fn resolve_data_root() -> OsString {
    match env::var_os("LUMBARLABEL_DATA_ROOT") {
        Some(value) if !value.is_empty() => value,
        _ => persisted_data_root()
            .unwrap_or_else(default_data_root)
            .into_os_string(),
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

fn sidecar_file_names() -> &'static [&'static str] {
    #[cfg(windows)]
    {
        &["lumbarlabel-api.exe"]
    }
    #[cfg(not(windows))]
    {
        &["lumbarlabel-api"]
    }
}

fn sidecar_in_dir(dir: &Path) -> Option<PathBuf> {
    for name in sidecar_file_names() {
        let candidates = [
            dir.join(name),
            dir.join("bin").join(name),
            dir.join("resources").join(name),
            dir.join("resources").join("bin").join(name),
        ];
        for candidate in candidates {
            if candidate.is_file() {
                return Some(candidate);
            }
        }
    }
    None
}

/// Find the bundled sidecar next to the app executable or in Tauri's resource dir.
fn find_bundled_sidecar(resource_dir: Option<&Path>) -> Option<PathBuf> {
    let mut roots: Vec<PathBuf> = Vec::new();
    if let Ok(exe) = env::current_exe() {
        if let Some(parent) = exe.parent() {
            roots.push(parent.to_path_buf());
        }
    }
    if let Some(rd) = resource_dir {
        roots.push(rd.to_path_buf());
    }
    for root in roots {
        if let Some(found) = sidecar_in_dir(&root) {
            return Some(found);
        }
    }
    None
}

/// Sidecar resolution order:
/// 1. `LUMBARLABEL_API_SIDECAR` explicit executable path;
/// 2. bundled resource executable next to the app binary / in resource_dir;
/// 3. dev fallback: repo `.venv` Python running `-m lumbarlabel.api`.
fn resolve_sidecar(resource_dir: Option<&Path>) -> Option<Sidecar> {
    if let Some(value) = env::var_os(SIDECAR_ENV) {
        if !value.is_empty() {
            let path = PathBuf::from(&value);
            if path.is_file() {
                return Some(Sidecar::Bundled { exe: path });
            }
            eprintln!(
                "[lumbarlabel] {} does not point to a file: {}; falling back to bundled/dev sidecar",
                SIDECAR_ENV,
                path.display()
            );
        }
    }

    if let Some(exe) = find_bundled_sidecar(resource_dir) {
        return Some(Sidecar::Bundled { exe });
    }

    let repo_root = resolve_repo_root()?;
    let python = resolve_python(&repo_root);
    Some(Sidecar::Python { repo_root, python })
}

fn apply_spawn_options(command: &mut Command) {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        command.creation_flags(CREATE_NO_WINDOW);
    }
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        command.process_group(0);
    }
    #[cfg(not(any(windows, unix)))]
    {
        let _ = command;
    }
}

fn spawn_bundled_sidecar(
    exe: &Path,
    port: u16,
    token: &str,
    data_root: &OsString,
) -> Result<Child, String> {
    let mut command = Command::new(exe);
    command
        .arg("--host")
        .arg(API_HOST)
        .arg("--port")
        .arg(port.to_string())
        .arg("--data-root")
        .arg(data_root)
        .env("LUMBARLABEL_API_TOKEN", token)
        .env_remove("PYTHONPATH")
        .env_remove("PYTHONHOME")
        .env("PYTHONIOENCODING", "utf-8")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    if let Some(dir) = exe.parent() {
        command.current_dir(dir);
    }
    apply_spawn_options(&mut command);
    command.spawn().map_err(|err| {
        format!(
            "failed to spawn bundled API sidecar ({}): {}",
            exe.display(),
            err
        )
    })
}

fn spawn_python_sidecar(
    repo_root: &Path,
    python: &OsString,
    port: u16,
    token: &str,
    data_root: &OsString,
) -> Result<Child, String> {
    let mut command = Command::new(python);
    command
        .arg("-m")
        .arg("lumbarlabel.api")
        .arg("--host")
        .arg(API_HOST)
        .arg("--port")
        .arg(port.to_string())
        .arg("--data-root")
        .arg(data_root)
        .env("LUMBARLABEL_API_TOKEN", token)
        .current_dir(repo_root)
        .env("PYTHONPATH", build_pythonpath(repo_root))
        .env("PYTHONNOUSERSITE", "1")
        .env("PYTHONIOENCODING", "utf-8")
        .env("PYTHONUNBUFFERED", "1")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    apply_spawn_options(&mut command);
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

/// Spawn the API sidecar on the chosen port with the per-launch token and poll
/// `/api/health` on that port for up to 25s in the background. Never reuses an
/// existing server (its token is unknown).
fn launch_sidecar(
    resource_dir: Option<&Path>,
    port: u16,
    token: &str,
) -> Option<SidecarProcess> {
    let data_root = resolve_data_root();
    let Some(sidecar) = resolve_sidecar(resource_dir) else {
        eprintln!(
            "[lumbarlabel] no API sidecar found (set LUMBARLABEL_API_SIDECAR, bundle lumbarlabel-api, or use a repo checkout with `uv sync`); API not started"
        );
        return None;
    };

    let result = match &sidecar {
        Sidecar::Bundled { exe } => spawn_bundled_sidecar(exe, port, token, &data_root),
        Sidecar::Python { repo_root, python } => {
            spawn_python_sidecar(repo_root, python, port, token, &data_root)
        }
    };

    match result {
        Ok(mut child) => {
            eprintln!(
                "[lumbarlabel] spawned API sidecar ({}) on http://{}:{} (data_root={}, token auth enabled)",
                sidecar.describe(),
                API_HOST,
                port,
                data_root.to_string_lossy()
            );
            if let Some(stdout) = child.stdout.take() {
                forward_output(stdout, "api");
            }
            if let Some(stderr) = child.stderr.take() {
                forward_output(stderr, "api");
            }
            let process = SidecarProcess::new(child);

            std::thread::spawn(move || {
                let deadline = Instant::now() + HEALTH_TIMEOUT;
                loop {
                    if api_healthy(port, Duration::from_millis(400)) {
                        eprintln!(
                            "[lumbarlabel] API health check OK at http://{}:{}",
                            API_HOST, port
                        );
                        break;
                    }
                    if Instant::now() >= deadline {
                        eprintln!(
                            "[lumbarlabel] API did not become healthy within {}s on port {}; the window stays open and the frontend will report API unavailable until it responds",
                            HEALTH_TIMEOUT.as_secs(),
                            port
                        );
                        break;
                    }
                    std::thread::sleep(Duration::from_millis(250));
                }
            });

            Some(process)
        }
        Err(err) => {
            eprintln!("[lumbarlabel] {err}");
            None
        }
    }
}

/// Generate the per-launch token, choose a free loopback port, spawn the sidecar
/// and return the config exposed to the frontend via `get_api_config`.
fn start_api(resource_dir: Option<&Path>) -> (ApiConfig, Option<SidecarProcess>) {
    let fallback_base = format!("http://{}:{}/api", API_HOST, PREFERRED_API_PORT);
    let token = match generate_api_token() {
        Ok(token) => token,
        Err(err) => {
            eprintln!(
                "[lumbarlabel] failed to generate API token ({err}); API sidecar not started"
            );
            return (
                ApiConfig {
                    api_base: fallback_base,
                    token: String::new(),
                },
                None,
            );
        }
    };

    let Some(port) = choose_free_port() else {
        eprintln!("[lumbarlabel] could not find a free loopback port; API sidecar not started");
        return (
            ApiConfig {
                api_base: fallback_base,
                token,
            },
            None,
        );
    };

    eprintln!(
        "[lumbarlabel] selected loopback API port {} for this launch",
        port
    );
    let config = ApiConfig {
        api_base: format!("http://{}:{}/api", API_HOST, port),
        token: token.clone(),
    };
    let process = launch_sidecar(resource_dir, port, &token);
    (config, process)
}

fn stop_sidecar(app_handle: &tauri::AppHandle) {
    if let Some(state) = app_handle.try_state::<SidecarState>() {
        if let Ok(mut guard) = state.process.lock() {
            if let Some(mut process) = guard.take() {
                eprintln!("[lumbarlabel] stopping API sidecar");
                process.kill();
            }
        }
    }
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    let app = tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .invoke_handler(tauri::generate_handler![get_api_config])
        .setup(|app| {
            let resource_dir = app.path().resource_dir().ok();
            let (api_config, process) = start_api(resource_dir.as_deref());
            app.manage(SidecarState {
                process: Mutex::new(process),
            });
            app.manage(api_config);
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
