use std::io::Cursor;
use std::path::Path;
use std::sync::{Arc, Mutex};

use axum::body::Body;
use axum::http::{HeaderMap, Request, StatusCode};
use lumbarlabel_api::server::build_router;
use lumbarlabel_api::state::ApiState;
use serde_json::Value;
use tower::ServiceExt;

static ENV_LOCK: Mutex<()> = Mutex::new(());

struct VarGuard {
    name: &'static str,
    previous: Option<String>,
}

impl VarGuard {
    fn set(name: &'static str, value: &str) -> Self {
        let previous = std::env::var(name).ok();
        std::env::set_var(name, value);
        Self { name, previous }
    }
    fn remove(name: &'static str) -> Self {
        let previous = std::env::var(name).ok();
        std::env::remove_var(name);
        Self { name, previous }
    }
}

impl Drop for VarGuard {
    fn drop(&mut self) {
        match &self.previous {
            Some(value) => std::env::set_var(self.name, value),
            None => std::env::remove_var(self.name),
        }
    }
}

fn make_subject(data_root: &Path) -> std::path::PathBuf {
    let root = data_root.join("0001");
    let high = root.join("high_dose");
    let low = root.join("low_dose");
    std::fs::create_dir_all(&high).unwrap();
    std::fs::create_dir_all(&low).unwrap();
    let image = image::RgbImage::from_fn(160, 120, |x, y| {
        let value = (110.0 + 45.0 * (x as f32 / 7.0).sin() * (y as f32 / 5.0).cos()) as u8;
        image::Rgb([value, value, value])
    });
    image.save(high.join("R01.jpg")).unwrap();
    for index in 1..=4 {
        image.save(low.join(format!("f{index:04}.jpg"))).unwrap();
    }
    root
}

fn static_dir(temp: &Path) -> std::path::PathBuf {
    let dir = temp.join("static");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("index.html"), "<html>INDEX</html>").unwrap();
    std::fs::write(dir.join("app.js"), "console.log(1)").unwrap();
    dir
}

async fn send(
    app: &axum::Router,
    method: &str,
    uri: &str,
    body: Option<&str>,
    headers: &[(&str, &str)],
) -> (StatusCode, HeaderMap, Vec<u8>) {
    let mut builder = Request::builder().method(method).uri(uri);
    for (name, value) in headers {
        builder = builder.header(*name, *value);
    }
    if let Some(text) = body {
        if !headers
            .iter()
            .any(|(name, _)| name.eq_ignore_ascii_case("content-length"))
        {
            builder = builder.header("Content-Length", text.len().to_string());
        }
    }
    let request = builder
        .body(match body {
            Some(text) => Body::from(text.to_string()),
            None => Body::empty(),
        })
        .unwrap();
    let response = app.clone().oneshot(request).await.unwrap();
    let status = response.status();
    let headers = response.headers().clone();
    let bytes = axum::body::to_bytes(response.into_body(), usize::MAX)
        .await
        .unwrap()
        .to_vec();
    (status, headers, bytes)
}

fn json(bytes: &[u8]) -> Value {
    serde_json::from_slice(bytes).unwrap()
}

#[tokio::test]
async fn auth_cors_static_and_body_validation() {
    let _lock = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let temp = tempfile::tempdir().unwrap();
    let data_root = temp.path().join("data");
    std::fs::create_dir_all(&data_root).unwrap();
    make_subject(&data_root);
    let static_path = static_dir(temp.path());
    std::fs::write(temp.path().join("secret.txt"), "SECRET").unwrap();

    let _cfg = VarGuard::set(
        "LUMBARLABEL_CONFIG_DIR",
        &temp.path().join("config").to_string_lossy(),
    );
    let _guard = VarGuard::set("LUMBARLABEL_API_TOKEN", "tok-test");
    let state = Arc::new(ApiState::new(
        Some(&data_root.to_string_lossy()),
        Some(&static_path.to_string_lossy()),
    ));
    let app = build_router(state);

    let (status, _, body) = send(&app, "GET", "/api/health", None, &[]).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(json(&body)["version"], lumbarlabel_core::version());

    let (status, _, body) = send(&app, "GET", "/api/subjects", None, &[]).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    assert_eq!(json(&body)["error"], "unauthorized");
    let (status, _, _) = send(
        &app,
        "GET",
        "/api/subjects",
        None,
        &[("X-LumbarLabel-Token", "wrong")],
    )
    .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    let (status, _, _) = send(
        &app,
        "GET",
        "/api/subjects",
        None,
        &[("X-LumbarLabel-Token", "tok-test")],
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let (status, _, _) = send(&app, "GET", "/api/subjects?token=tok-test", None, &[]).await;
    assert_eq!(status, StatusCode::OK);

    // Mutations require token, allowed Origin, JSON content type and JSON object body.
    let (status, _, _) = send(
        &app,
        "POST",
        "/api/backup/create",
        Some(r#"{"subject":"0001"}"#),
        &[("Content-Type", "application/json")],
    )
    .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    let (status, _, _) = send(
        &app,
        "POST",
        "/api/backup/create",
        Some(r#"{"subject":"0001"}"#),
        &[("X-LumbarLabel-Token", "tok-test")],
    )
    .await;
    assert_eq!(status, StatusCode::UNSUPPORTED_MEDIA_TYPE);
    let (status, _, _) = send(
        &app,
        "POST",
        "/api/backup/create",
        Some(r#"{"subject":"0001"}"#),
        &[
            ("X-LumbarLabel-Token", "tok-test"),
            ("Content-Type", "application/json"),
            ("Origin", "https://evil.example"),
        ],
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    let (status, _, body) = send(
        &app,
        "POST",
        "/api/backup/create",
        Some("{bad"),
        &[
            ("X-LumbarLabel-Token", "tok-test"),
            ("Content-Type", "application/json"),
        ],
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(json(&body)["error"], "invalid JSON request body");
    let (status, _, body) = send(
        &app,
        "POST",
        "/api/backup/create",
        Some("[]"),
        &[
            ("X-LumbarLabel-Token", "tok-test"),
            ("Content-Type", "application/json"),
        ],
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(json(&body)["error"], "request body must be a JSON object");

    let allowed_origin = "http://127.0.0.1:5173";
    let (status, headers, _) = send(
        &app,
        "POST",
        "/api/backup/create",
        Some(r#"{"subject":"0001"}"#),
        &[
            ("X-LumbarLabel-Token", "tok-test"),
            ("Content-Type", "application/json; charset=utf-8"),
            ("Origin", allowed_origin),
        ],
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        headers
            .get("access-control-allow-origin")
            .and_then(|v| v.to_str().ok()),
        Some(allowed_origin)
    );

    let (status, headers, _) = send(
        &app,
        "OPTIONS",
        "/api/measurements/save",
        None,
        &[("Origin", allowed_origin)],
    )
    .await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    assert_eq!(
        headers
            .get("access-control-allow-origin")
            .and_then(|v| v.to_str().ok()),
        Some(allowed_origin)
    );
    let (status, headers, _) = send(
        &app,
        "OPTIONS",
        "/api/measurements/save",
        None,
        &[("Origin", "https://evil.example")],
    )
    .await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    assert!(headers.get("access-control-allow-origin").is_none());

    // Static files, SPA fallback and traversal protection.
    let (status, headers, body) = send(&app, "GET", "/", None, &[]).await;
    assert_eq!(status, StatusCode::OK);
    assert!(String::from_utf8_lossy(&body).contains("INDEX"));
    assert_eq!(
        headers.get("content-type").and_then(|v| v.to_str().ok()),
        Some("text/html; charset=utf-8")
    );
    assert_eq!(
        headers.get("cache-control").and_then(|v| v.to_str().ok()),
        Some("no-cache")
    );
    let (status, headers, body) = send(&app, "GET", "/app.js", None, &[]).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        headers.get("content-type").and_then(|v| v.to_str().ok()),
        Some("text/javascript; charset=utf-8")
    );
    assert_eq!(body, b"console.log(1)");
    let (status, _, body) = send(&app, "GET", "/some/spa/route", None, &[]).await;
    assert_eq!(status, StatusCode::OK);
    assert!(String::from_utf8_lossy(&body).contains("INDEX"));
    let (status, _, body) = send(&app, "GET", "/%2e%2e/secret.txt", None, &[]).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert!(String::from_utf8_lossy(&body).contains("forbidden static path"));

    let (status, _, body) = send(
        &app,
        "POST",
        "/api/nope",
        Some("{}"),
        &[
            ("X-LumbarLabel-Token", "tok-test"),
            ("Content-Type", "application/json"),
        ],
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert_eq!(json(&body)["error"], "not found");
}

#[tokio::test]
async fn read_only_endpoints_and_annotation_workflow() {
    let _lock = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let _token = VarGuard::remove("LUMBARLABEL_API_TOKEN");
    let temp = tempfile::tempdir().unwrap();
    let data_root = temp.path().join("data");
    let subject = make_subject(&data_root);
    let _cfg = VarGuard::set(
        "LUMBARLABEL_CONFIG_DIR",
        &temp.path().join("config").to_string_lossy(),
    );
    let state = Arc::new(ApiState::new(Some(&data_root.to_string_lossy()), None));
    let app = build_router(state);

    // Read-only calls must not create the .anno directory.
    let (status, _, body) = send(&app, "GET", "/api/subjects", None, &[]).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(json(&body)["subjects"][0]["name"], "0001");
    let (status, _, _) = send(
        &app,
        "GET",
        "/api/frames?subject=0001&series=low_dose",
        None,
        &[],
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let (status, _, _) = send(
        &app,
        "GET",
        "/api/context?subject=0001&series=low_dose&frame=f0001.jpg",
        None,
        &[],
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let (status, headers, image_bytes) = send(
        &app,
        "GET",
        "/api/image?subject=0001&series=low_dose&frame=f0001.jpg&mode=display",
        None,
        &[],
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        headers.get("content-type").and_then(|v| v.to_str().ok()),
        Some("image/png")
    );
    assert_eq!(&image_bytes[..8], b"\x89PNG\r\n\x1a\n");
    assert!(!subject.join(".anno").exists());

    let post = |path: &'static str, body: Value| {
        let app = app.clone();
        async move {
            let (status, _, bytes) = send(
                &app,
                "POST",
                path,
                Some(&body.to_string()),
                &[("Content-Type", "application/json")],
            )
            .await;
            (status, json(&bytes))
        }
    };

    let (status, saved) = post(
        "/api/templates",
        serde_json::json!({
            "subject": "0001", "series": "low_dose", "frame": "f0001.jpg",
            "vertebra": "L3", "contour": [[20,20],[70,20],[70,80],[20,80]],
            "arc_indices": [0, 1], "sign": -1
        }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{saved}");
    assert_eq!(saved["template"]["version"], 1);
    let (status, headers, atlas) = send(
        &app,
        "GET",
        "/api/template_atlas?subject=0001",
        None,
        &[],
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        headers.get("content-type").and_then(|v| v.to_str().ok()),
        Some("image/png")
    );
    assert_eq!(&atlas[..8], b"\x89PNG\r\n\x1a\n");

    let (status, saved) = post(
        "/api/measurements/save",
        serde_json::json!({
            "subject": "0001", "series": "low_dose", "frame": "f0001.jpg",
            "vertebra": "L3",
            "transform": {"cx": 100, "cy": 100, "lam": 1.0, "phi_deg": 0}
        }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{saved}");
    assert_eq!(saved["frame_status"], "draft");

    let (status, confirmed) = post(
        "/api/measurements/confirm",
        serde_json::json!({
            "subject": "0001", "series": "low_dose", "frame": "f0001.jpg",
            "vertebrae": ["L3"]
        }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{confirmed}");
    assert_eq!(confirmed["frame_status"], "partial");

    let (status, conflict) = post(
        "/api/measurements/save",
        serde_json::json!({
            "subject": "0001", "series": "low_dose", "frame": "f0001.jpg",
            "vertebra": "L3",
            "transform": {"cx": 100, "cy": 100, "lam": 1.0, "phi_deg": 0}
        }),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT);
    assert!(conflict["error"]
        .as_str()
        .unwrap()
        .contains("refusing to overwrite confirmed"));

    let (status, _, history) = send(&app, "GET", "/api/history?subject=0001", None, &[]).await;
    assert_eq!(status, StatusCode::OK);
    assert!(json(&history)["undo_count"].as_u64().unwrap() >= 2);
    let (status, _) = post("/api/history/undo", serde_json::json!({"subject": "0001"})).await;
    assert_eq!(status, StatusCode::OK);
    let (status, redo) = post("/api/history/redo", serde_json::json!({"subject": "0001"})).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(redo["ok"], true);

    let (status, _, body) = send(&app, "GET", "/api/export/summary?subject=0001", None, &[]).await;
    assert_eq!(status, StatusCode::OK);
    assert!(json(&body)["frames"]["total"].as_u64().unwrap() >= 4);
    let (status, headers, zip_bytes) = send(
        &app,
        "GET",
        "/api/export?subject=0001&format=csv&series=low_dose",
        None,
        &[],
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        headers.get("content-type").and_then(|v| v.to_str().ok()),
        Some("application/zip")
    );
    let cursor = Cursor::new(zip_bytes);
    let mut archive = zip::ZipArchive::new(cursor).unwrap();
    assert!(archive.by_name("annotations.csv").is_ok());
    let (status, _, body) = send(&app, "GET", "/api/export/history?subject=0001", None, &[]).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(json(&body)["entries"][0]["filename"], "0001_measurements.csv.zip");

    let (status, _, body) = send(&app, "GET", "/api/export/qc-report?subject=0001", None, &[]).await;
    assert_eq!(status, StatusCode::OK);
    assert!(String::from_utf8_lossy(&body).contains("<html"));

    let (status, body) = post(
        "/api/branches",
        serde_json::json!({
            "subject": "0001", "series": "low_dose", "action": "flexion",
            "phase": "outbound", "start": "f0001.jpg", "end": "f0003.jpg"
        }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");

    let (status, missing) = post(
        "/api/missing",
        serde_json::json!({
            "subject": "0001", "series": "low_dose", "frame": "f0002.jpg",
            "vertebra": "L5", "reason": "occluded", "review_state": "draft"
        }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{missing}");
    let (status, cleared) = post(
        "/api/missing/clear",
        serde_json::json!({
            "subject": "0001", "series": "low_dose", "frame": "f0002.jpg",
            "vertebra": "L5"
        }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{cleared}");

    let (status, backup) = post("/api/backup/create", serde_json::json!({"subject": "0001"})).await;
    assert_eq!(status, StatusCode::OK, "{backup}");
    assert!(backup["backup"]["name"]
        .as_str()
        .unwrap()
        .starts_with("backup-"));

    let (status, _, body) = send(&app, "GET", "/api/agent/config", None, &[]).await;
    assert_eq!(status, StatusCode::OK);
    let config = json(&body);
    assert!(config.get("api_key").is_none());
    assert_eq!(config["configured"], false);

    let (status, _, body) = send(
        &app,
        "GET",
        "/api/agent/track_preflight?subject=0001&series=low_dose&frame=f0002.jpg",
        None,
        &[],
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert!(json(&body)["frames"].is_array());
}
