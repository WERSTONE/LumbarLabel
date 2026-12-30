"""HTTP route wiring regression tests for the 0.1.1+ feature batch."""
from __future__ import annotations

import http.client
import json
from pathlib import Path
import threading
from urllib.parse import urlencode

import numpy as np
from PIL import Image
import pytest

from lumbarlabel.api import ApiState, create_server
from lumbarlabel.core.models import Template
from lumbarlabel.core.session import Session


class Response:
    def __init__(self, status: int, headers: dict[str, str], body: bytes) -> None:
        self.status = status
        self.headers = headers
        self.body = body

    @property
    def content_type(self) -> str:
        return self.headers.get("content-type", "")

    def json(self):
        return json.loads(self.body.decode("utf-8"))


class Client:
    def __init__(self, host: str, port: int) -> None:
        self.host = host
        self.port = int(port)

    def request(self, method: str, path: str, *, json_body=None) -> Response:
        conn = http.client.HTTPConnection(self.host, self.port, timeout=15)
        headers = {}
        body = None
        if json_body is not None:
            body = json.dumps(json_body, ensure_ascii=False).encode("utf-8")
            headers["Content-Type"] = "application/json; charset=utf-8"
        try:
            conn.request(method, path, body=body, headers=headers)
            response = conn.getresponse()
            data = response.read()
            return Response(
                response.status,
                {k.lower(): v for k, v in response.getheaders()},
                data,
            )
        finally:
            conn.close()

    def get(self, path: str, query: dict | None = None) -> Response:
        if query:
            path = f"{path}?{urlencode(query)}"
        return self.request("GET", path)

    def post(self, path: str, payload: dict | None = None) -> Response:
        return self.request("POST", path, json_body=payload or {})


def _image(path: Path) -> None:
    path.parent.mkdir(parents=True, exist_ok=True)
    yy, xx = np.mgrid[0:120, 0:160]
    array = (110 + 40 * np.sin(xx / 7.0) * np.cos(yy / 5.0)).astype(np.uint8)
    Image.fromarray(array, mode="L").save(path)


def _template(root: Path, vertebra: str, source: str) -> None:
    session = Session(root)
    template = Template.build(
        vertebra,
        [[20, 20], [70, 20], [70, 80], [20, 80]],
        [0, 1],
        source,
        sign=1,
    )
    session.save_template(template)


@pytest.fixture()
def api(tmp_path: Path, monkeypatch: pytest.MonkeyPatch):
    monkeypatch.setenv("LUMBARLABEL_CONFIG_DIR", str(tmp_path / "config"))
    monkeypatch.delenv("LUMBARLABEL_DATA_ROOT", raising=False)
    data_root = tmp_path / "data"
    subject = data_root / "0001"
    for name in ("f1.jpg", "f2.jpg", "f3.jpg"):
        _image(subject / "high" / name)
    _template(subject, "L1", "high/f1.jpg")
    source = data_root / "0002"
    _image(source / "high" / "f1.jpg")
    _template(source, "L2", "high/f1.jpg")
    state = ApiState(data_root=data_root)
    server = create_server(state, host="127.0.0.1", port=0)
    host, port = server.server_address[:2]
    thread = threading.Thread(target=server.serve_forever, daemon=True)
    thread.start()
    try:
        yield {
            "client": Client(host, port),
            "state": state,
            "tmp_path": tmp_path,
            "data_root": data_root,
        }
    finally:
        server.shutdown()
        server.server_close()
        thread.join(timeout=5)


BASE = {"subject": "0001", "series": "high", "frame": "f1.jpg"}


def test_scan_image_thumbnail_and_templates_routes(api):
    client = api["client"]
    root = api["data_root"]
    scan = client.get("/api/settings/scan", {"path": str(root)})
    assert scan.status == 200
    body = scan.json()
    assert body["subject_count"] == 2
    assert body["total_images"] == 4
    missing_dir = api["tmp_path"] / "never-created"
    missing = client.get("/api/settings/scan", {"path": str(missing_dir)}).json()
    assert missing["exists"] is False
    assert not missing_dir.exists()

    image = client.get(
        "/api/image",
        {**BASE, "mode": "display", "max_size": 64},
    )
    assert image.status == 200
    assert image.content_type == "image/png"
    with Image.open(__import__("io").BytesIO(image.body)) as thumb:
        assert max(thumb.size) <= 64
    assert client.get("/api/image", {**BASE, "max_size": 8}).status == 400

    templates = client.get("/api/templates", {"subject": "0001"})
    assert templates.status == 200
    assert [v["source_image"] for v in templates.json()["templates"]["L1"]]

    imported = client.post(
        "/api/templates/import",
        {"subject": "0001", "source_subject": "0002", "vertebrae": ["L2"]},
    )
    assert imported.status == 200
    payload = imported.json()
    assert payload["imported"]["L2"][0]["source_image"]
    assert payload["templates"]["L2"]


def test_batch_preview_repeat_compare_and_qc_report_routes(api):
    client = api["client"]
    before = sorted(
        p.relative_to(api["data_root"]).as_posix()
        for p in (api["data_root"] / "0001" / ".anno").rglob("*.json")
    )
    preview = client.post(
        "/api/measurements/batch_preview",
        {**BASE, "vertebra": "L1", "count": 2},
    )
    assert preview.status == 200
    data = preview.json()
    assert data["total_planned"] == 2
    assert data["count_actual"] == 2
    after = sorted(
        p.relative_to(api["data_root"]).as_posix()
        for p in (api["data_root"] / "0001" / ".anno").rglob("*.json")
    )
    assert after == before or all(
        not p.startswith(".anno/frames/") for p in after
    )

    saved = client.post(
        "/api/measurements/save",
        {
            **BASE,
            "vertebra": "L1",
            "transform": {"cx": 60.0, "cy": 50.0, "lam": 0.8, "phi_deg": 0.0},
            "review_state": "confirmed",
        },
    )
    assert saved.status == 200, saved.body
    empty_compare = client.get(
        "/api/repeats/compare",
        {**BASE, "repeat": "R9", "allow_empty": 1},
    )
    assert empty_compare.status == 200
    assert empty_compare.json()["summary"]["missing_in_repeat"] == 1
    assert client.get("/api/repeats/compare", {**BASE, "repeat": "R9"}).status == 404

    report = client.get("/api/export/qc-report", {"subject": "0001"})
    assert report.status == 200
    assert "text/html" in report.content_type
    assert "LumbarLabel 质控报告" in report.body.decode("utf-8")


def test_backup_routes_and_agent_retry_route(api):
    client = api["client"]
    status = client.get("/api/backup", {"subject": "0001"})
    assert status.status == 200
    assert status.json()["health"]["ok"] is True

    created = client.post("/api/backup/create", {"subject": "0001"})
    assert created.status == 200
    name = created.json()["backup"]["name"]
    assert name.endswith(".zip")

    denied = client.post("/api/backup/restore", {"subject": "0001", "name": name})
    assert denied.status == 409
    restored = client.post(
        "/api/backup/restore",
        {"subject": "0001", "name": name, "overwrite_confirmed": True},
    )
    assert restored.status == 200
    assert restored.json()["restored_from"] == name

    retry = client.post("/api/agent/jobs/does-not-exist/retry", {})
    assert retry.status == 404


def test_round3_analytics_qc_history_export_routes(api):
    client = api["client"]

    curves = client.get(
        "/api/analytics/curves", {"subject": "0001", "series": "high"}
    )
    assert curves.status == 200
    curve_payload = curves.json()
    assert curve_payload["series"] == "high"
    assert len(curve_payload["frames"]) == 3
    assert len(curve_payload["vertebrae"]) == 6

    qc_settings = client.get("/api/qc/settings", {"subject": "0001"})
    assert qc_settings.status == 200
    thresholds = qc_settings.json()["thresholds"]
    assert thresholds["angle_threshold"] == 25.0
    updated = client.post(
        "/api/qc/settings",
        {"subject": "0001", "thresholds": {"angle_threshold": 18.5}},
    )
    assert updated.status == 200
    assert updated.json()["thresholds"]["angle_threshold"] == 18.5
    ignored = client.post(
        "/api/qc/ignore",
        {
            "subject": "0001",
            "series": "high",
            "frame": "f1.jpg",
            "vertebra": "L1",
            "kind": "low_edge_score",
        },
    )
    assert ignored.status == 200
    assert len(ignored.json()["ignored"]) == 1
    cleared = client.post("/api/qc/ignore/clear", {"subject": "0001"})
    assert cleared.status == 200
    assert cleared.json()["ignored"] == []

    saved = client.post(
        "/api/measurements/save",
        {
            **BASE,
            "vertebra": "L1",
            "transform": {"cx": 60.0, "cy": 50.0, "lam": 0.8, "phi_deg": 0.0},
            "review_state": "confirmed",
        },
    )
    assert saved.status == 200, saved.body
    log = client.get("/api/history/log", {"subject": "0001"})
    assert log.status == 200
    log_payload = log.json()
    assert log_payload["position"] == 1
    assert log_payload["entries"][-1]["state"] == "applied"
    jumped = client.post("/api/history/jump", {"subject": "0001", "position": 0})
    assert jumped.status == 200
    assert jumped.json()["history"]["undo_count"] == 0
    log_after = client.get("/api/history/log", {"subject": "0001"}).json()
    assert log_after["position"] == 0
    assert log_after["entries"][-1]["state"] == "undone"

    summary = client.get(
        "/api/export/summary",
        {
            "subject": "0001",
            "series": "high",
            "frame_start": "f1.jpg",
            "frame_end": "f2.jpg",
        },
    )
    assert summary.status == 200
    assert summary.json()["frames"]["total"] == 2
    exported = client.get(
        "/api/export",
        {
            "subject": "0001",
            "format": "csv",
            "series": "high",
            "frame_start": "f1.jpg",
            "frame_end": "f1.jpg",
        },
    )
    assert exported.status == 200
    assert exported.content_type == "application/zip"
    history = client.get("/api/export/history", {"subject": "0001"})
    assert history.status == 200
    entries = history.json()["entries"]
    assert entries and entries[0]["format"] == "csv"
    assert entries[0]["frame_start"] == "f1.jpg"

    mcp = client.get("/api/mcp/config", {"client": "cursor"})
    assert mcp.status == 200
    mcp_payload = mcp.json()
    assert mcp_payload["client"] == "cursor"
    assert "mcpServers" in mcp_payload["config"]
    assert client.get("/api/mcp/config", {"client": "bad"}).status == 400


def test_round3_template_library_routes(api):
    client = api["client"]
    listed = client.get("/api/template-library")
    assert listed.status == 200
    assert listed.json()["entries"] == []
    saved = client.post(
        "/api/template-library/save",
        {"subject": "0001", "name": "共享 L1", "vertebrae": ["L1"]},
    )
    assert saved.status == 200, saved.body
    entry = saved.json()["entry"]
    assert entry["name"] == "共享 L1"
    assert entry["vertebrae"] == ["L1"]
    listed = client.get("/api/template-library").json()
    assert len(listed["entries"]) == 1
    imported = client.post(
        "/api/template-library/import",
        {"subject": "0002", "entry_id": entry["id"]},
    )
    assert imported.status == 200, imported.body
    imported_payload = imported.json()
    assert imported_payload["imported"]["L1"]
    assert imported_payload["templates"]["L1"]
    deleted = client.post(
        "/api/template-library/delete", {"id": entry["id"]}
    )
    assert deleted.status == 200
    assert deleted.json()["entries"] == []
