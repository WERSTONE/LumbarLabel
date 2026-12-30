"""HTTP API sidecar tests using a real local server on an ephemeral port."""
from __future__ import annotations

import http.client
import io
import json
import logging
from pathlib import Path
import threading
from types import SimpleNamespace
from urllib.parse import urlencode
import zipfile

import numpy as np
from PIL import Image
import pytest

from lumbarlabel import __version__
from lumbarlabel.api import ApiState, create_server
from lumbarlabel.core.models import VERTEBRAE, Template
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

    def request(
        self,
        method: str,
        path: str,
        *,
        json_body=None,
        raw_body: bytes | None = None,
        headers: dict[str, str] | None = None,
    ) -> Response:
        conn = http.client.HTTPConnection(self.host, self.port, timeout=20)
        request_headers = dict(headers or {})
        body = None
        if json_body is not None:
            body = json.dumps(json_body, ensure_ascii=False).encode("utf-8")
            request_headers.setdefault(
                "Content-Type", "application/json; charset=utf-8"
            )
        elif raw_body is not None:
            body = raw_body
        try:
            conn.request(method, path, body=body, headers=request_headers)
            response = conn.getresponse()
            data = response.read()
            return Response(
                response.status,
                {key.lower(): value for key, value in response.getheaders()},
                data,
            )
        finally:
            conn.close()

    def get(self, path: str, query: dict | None = None) -> Response:
        if query:
            encoded = urlencode(query)
            path = f"{path}?{encoded}"
        return self.request("GET", path)

    def post(self, path: str, payload: dict) -> Response:
        return self.request("POST", path, json_body=payload)


def _make_image(path: Path, value: int | None = None) -> None:
    path.parent.mkdir(parents=True, exist_ok=True)
    if value is None:
        yy, xx = np.mgrid[0:120, 0:160]
        array = (110 + 45 * np.sin(xx / 7.0) * np.cos(yy / 5.0)).astype(
            np.uint8
        )
    else:
        array = np.full((120, 160), value, dtype=np.uint8)
    Image.fromarray(array, mode="L").save(path)


def _template(root: Path, vertebra: str, source: str, sign: int = 1):
    session = Session(root)
    template = Template.build(
        vertebra,
        [[20, 20], [70, 20], [70, 80], [20, 80]],
        [0, 1],
        source,
        sign=sign,
    )
    session.save_template(template)
    return template


@pytest.fixture()
def api(tmp_path: Path, monkeypatch: pytest.MonkeyPatch):
    monkeypatch.delenv("LUMBARLABEL_ALLOW_ANY_PATH", raising=False)
    data_root = tmp_path / "data"
    subject = data_root / "0001"
    high = subject / "高剂量X线"
    low = subject / "低剂量X线序列"
    _make_image(high / "R01.jpg", 25)
    _make_image(high / "R02.jpg", 35)
    for index in range(1, 4):
        _make_image(low / f"f{index:04d}.jpg")

    # L3 has two template variants (versions 1 and 2); L2 has one variant.
    _template(subject, "L3", "高剂量X线/R01.jpg", sign=-1)
    _template(subject, "L3", "高剂量X线/R02.jpg", sign=1)
    _template(subject, "L2", "高剂量X线/R01.jpg", sign=1)

    static_dir = tmp_path / "dist"
    (static_dir / "assets").mkdir(parents=True)
    index_html = "<!doctype html><html><body><div id='root'>spa</div></body></html>"
    app_js = "console.log('lumbarlabel');"
    (static_dir / "index.html").write_text(index_html, encoding="utf-8")
    (static_dir / "assets" / "app.js").write_text(app_js, encoding="utf-8")
    secret = tmp_path / "secret.txt"
    secret.write_text("TOP-SECRET-OUTSIDE-STATIC", encoding="utf-8")

    state = ApiState(data_root=data_root, static_dir=static_dir)
    server = create_server(state, host="127.0.0.1", port=0)
    host, port = server.server_address[:2]
    thread = threading.Thread(target=server.serve_forever, daemon=True)
    thread.start()
    client = Client(host, port)
    try:
        yield SimpleNamespace(
            client=client,
            tmp_path=tmp_path,
            data_root=data_root,
            subject=subject,
            high=high,
            low=low,
            static_dir=static_dir,
            index_html=index_html,
            app_js=app_js,
            secret=secret,
            state=state,
            server=server,
        )
    finally:
        server.shutdown()
        server.server_close()
        thread.join(timeout=5)


def test_health_subjects_series_frames_and_context(api):
    health = api.client.get("/api/health")
    assert health.status == 200
    assert health.content_type.startswith("application/json")
    assert "charset=utf-8" in health.content_type.lower()
    health_data = health.json()
    assert health_data["ok"] is True
    assert health_data["version"] == __version__
    assert health_data["data_root"] == str(api.data_root.resolve())

    subjects = api.client.get("/api/subjects")
    assert subjects.status == 200
    rows = subjects.json()["subjects"]
    assert [row["name"] for row in rows] == ["0001"]
    assert rows[0]["path"] == str(api.subject.resolve())
    assert rows[0]["total_images"] == 5
    assert {
        (item["name"], item["kind"], item["count"])
        for item in rows[0]["series"]
    } == {
        ("高剂量X线", "high_dose", 2),
        ("低剂量X线序列", "low_dose", 3),
    }

    series = api.client.get("/api/series", {"subject": "0001"})
    assert series.status == 200
    series_data = series.json()
    assert series_data["subject"] == "0001"
    by_name = {item["name"]: item for item in series_data["series"]}
    assert set(by_name) == {"高剂量X线", "低剂量X线序列"}
    assert set(by_name["低剂量X线序列"]) == {
        "name",
        "kind",
        "count",
        "first",
        "last",
    }
    low = by_name["低剂量X线序列"]
    assert low["kind"] == "low_dose"
    assert low["count"] == 3
    assert low["first"] == "f0001.jpg"
    assert low["last"] == "f0003.jpg"

    frames = api.client.get(
        "/api/frames",
        {
            "subject": "0001",
            "series": "低剂量X线序列",
            "offset": 0,
            "limit": 5000,
        },
    )
    assert frames.status == 200
    frames_data = frames.json()
    assert frames_data["subject"] == "0001"
    assert frames_data["series"] == "低剂量X线序列"
    assert frames_data["kind"] == "low_dose"
    assert frames_data["count"] == 3
    assert frames_data["offset"] == 0
    assert frames_data["frames"] == [
        {"name": "f0001.jpg", "stem": "f0001", "status": "none", "drafts": 0, "ai_drafts": 0},
        {"name": "f0002.jpg", "stem": "f0002", "status": "none", "drafts": 0, "ai_drafts": 0},
        {"name": "f0003.jpg", "stem": "f0003", "status": "none", "drafts": 0, "ai_drafts": 0},
    ]

    bad_frames = api.client.get(
        "/api/frames",
        {"subject": "0001", "series": "低剂量X线序列", "status": "bogus"},
    )
    assert bad_frames.status == 400
    assert set(bad_frames.json()) >= {"error", "detail"}

    context = api.client.get(
        "/api/context",
        {
            "subject": "0001",
            "series": "低剂量X线序列",
            "frame": "f0001.jpg",
        },
    )
    assert context.status == 200
    ctx = context.json()
    assert ctx["subject"] == "0001"
    assert ctx["series"] == "低剂量X线序列"
    assert ctx["kind"] == "low_dose"
    assert ctx["frame"] == "f0001.jpg"
    assert ctx["frame_stem"] == "f0001"
    assert ctx["frame_index"] == 1
    assert ctx["frame_count"] == 3
    assert ctx["image_size"] == [160, 120]
    assert ctx["frame_status"] == "none"
    assert ctx["unrecorded"] == list(VERTEBRAE)
    assert ctx["annotations"] == {}
    assert ctx["missing"] == {}
    detail = ctx["frame_detail"]
    assert detail["width"] == 160
    assert detail["height"] == 120
    assert detail["vertebrae"] == {}
    assert detail["missing"] == {}
    assert detail["image"].endswith("低剂量X线序列/f0001.jpg")
    assert isinstance(detail["updated_at"], str)
    assert ctx["branches"] == []
    assert ctx["active_branches"] == []

    assert set(ctx["templates"]) == set(VERTEBRAE)
    assert ctx["templates"]["L2"][0]["version"] == 1
    l3_variants = ctx["templates"]["L3"]
    assert [item["version"] for item in l3_variants] == [1, 2]
    assert [item["active"] for item in l3_variants] == [False, True]
    for variant in l3_variants:
        assert len(variant["contour"]) == 4
        assert len(variant["centroid"]) == 2
        assert len(variant["bbox"]) == 4
        endplate = variant["endplate"]
        assert {
            "angle_deg",
            "sign",
            "arc_points",
        } <= set(endplate)
        assert len(endplate["arc_points"]) >= 2
        assert variant["source_image"].startswith("高剂量X线/")


def test_image_raw_display_params_and_cache(api):
    query = {
        "subject": "0001",
        "series": "低剂量X线序列",
        "frame": "f0001.jpg",
    }
    raw = api.client.get(
        "/api/image", {**query, "mode": "raw"}
    )
    assert raw.status == 200
    assert raw.content_type == "image/jpeg"
    assert raw.body == (api.low / "f0001.jpg").read_bytes()

    display_query = {
        **query,
        "mode": "display",
        "invert": "0",
        "enhance": "1",
        "denoise": "0",
        "temporal_window": "0",
    }
    display = api.client.get("/api/image", display_query)
    assert display.status == 200
    assert display.content_type == "image/png"
    assert display.body.startswith(b"\x89PNG\r\n\x1a\n")
    with Image.open(io.BytesIO(display.body)) as image:
        assert image.size == (160, 120)
        assert image.mode == "L"

    # Same request is served from the in-memory cache with identical bytes.
    again = api.client.get("/api/image", display_query)
    assert again.status == 200
    assert again.body == display.body

    no_enhance = api.client.get(
        "/api/image",
        {**query, "mode": "display", "invert": "0", "enhance": "0"},
    )
    inverted = api.client.get(
        "/api/image",
        {**query, "mode": "display", "invert": "1", "enhance": "0"},
    )
    assert no_enhance.status == 200
    assert inverted.status == 200
    with Image.open(io.BytesIO(no_enhance.body)) as image:
        normal_pixels = np.asarray(image).copy()
    with Image.open(io.BytesIO(inverted.body)) as image:
        inverted_pixels = np.asarray(image).copy()
    assert normal_pixels.shape == (120, 160)
    assert inverted_pixels.shape == (120, 160)
    assert not np.array_equal(normal_pixels, inverted_pixels)
    assert np.allclose(normal_pixels.astype(int) + inverted_pixels.astype(int), 255)

    temporal = api.client.get(
        "/api/image",
        {
            **query,
            "mode": "display",
            "invert": "0",
            "enhance": "1",
            "denoise": "1",
            "temporal_window": "1",
        },
    )
    assert temporal.status == 200
    assert temporal.content_type == "image/png"
    with Image.open(io.BytesIO(temporal.body)) as image:
        assert image.size == (160, 120)

    bad_mode = api.client.get("/api/image", {**query, "mode": "bogus"})
    assert bad_mode.status == 400
    assert set(bad_mode.json()) >= {"error", "detail"}


def test_resolve_standard_bbox_quad_endplate_and_variant_requirement(api):
    base_query = {
        "subject": "0001",
        "series": "低剂量X线序列",
        "frame": "f0001.jpg",
    }

    def resolve(vertebra: str, candidate: dict, **extra):
        payload = {
            **base_query,
            "vertebra": vertebra,
            "candidate": candidate,
            **extra,
        }
        return api.client.post("/api/resolve", payload)

    standard = resolve(
        "L2",
        {
            "cx": 80.0,
            "cy": 60.0,
            "lam": 0.5,
            "phi_deg": 5.0,
            "sign": -1,
        },
    )
    assert standard.status == 200
    cand = standard.json()["candidate"]
    assert {
        "vertebra",
        "cx",
        "cy",
        "lam",
        "phi_deg",
        "angle_deg",
        "sign",
        "area_px2",
        "contour",
        "centroid",
        "bbox",
        "endplate_points",
        "input_mode",
        "lam_clamped",
        "template_version",
        "template_source",
    } <= set(cand)
    assert cand["vertebra"] == "L2"
    assert cand["cx"] == pytest.approx(80.0)
    assert cand["cy"] == pytest.approx(60.0)
    assert cand["lam"] == pytest.approx(0.5)
    assert cand["phi_deg"] == pytest.approx(5.0)
    assert cand["angle_deg"] == pytest.approx(5.0)
    assert cand["sign"] == -1
    assert cand["area_px2"] == pytest.approx(3000.0 * 0.25)
    assert len(cand["contour"]) == 4
    assert cand["centroid"] == [pytest.approx(80.0), pytest.approx(60.0)]
    assert cand["input_mode"] == "transform"
    assert cand["lam_clamped"] is False
    assert cand["template_version"] == 1
    assert cand["template_source"] == "高剂量X线/R01.jpg"
    assert len(cand["endplate_points"]) >= 2
    assert len(cand["bbox"]) == 4

    bbox = resolve("L2", {"bbox": [40, 30, 90, 90]})
    assert bbox.status == 200
    bc = bbox.json()["candidate"]
    assert bc["input_mode"] == "bbox"
    assert bc["cx"] == pytest.approx(65.0)
    assert bc["cy"] == pytest.approx(60.0)
    assert bc["lam"] == pytest.approx(1.0)
    assert bc["phi_deg"] == pytest.approx(0.0)
    assert bc["bbox"] == [40.0, 30.0, 90.0, 90.0]
    assert bc["contour"][0] == [pytest.approx(40.0), pytest.approx(30.0)]

    quad = resolve(
        "L2", {"quad": [[40, 30], [90, 30], [90, 90], [40, 90]]}
    )
    assert quad.status == 200
    qc = quad.json()["candidate"]
    assert qc["input_mode"] == "quad"
    assert qc["cx"] == pytest.approx(65.0)
    assert qc["cy"] == pytest.approx(60.0)
    assert qc["lam"] == pytest.approx(1.0)
    assert qc["phi_deg"] == pytest.approx(0.0)
    assert qc["endplate_points"]

    endplate = resolve("L2", {"endplate_points": [[40, 30], [90, 30]]})
    assert endplate.status == 200
    ec = endplate.json()["candidate"]
    assert ec["input_mode"] == "endplate_points"
    assert ec["cx"] == pytest.approx(65.0)
    assert ec["cy"] == pytest.approx(60.0)
    assert ec["lam"] == pytest.approx(1.0)
    assert ec["phi_deg"] == pytest.approx(0.0)
    assert ec["endplate_points"]

    # L3 has multiple variants: explicit version+source is required.
    ambiguous = resolve(
        "L3", {"cx": 80.0, "cy": 60.0, "lam": 0.5, "phi_deg": 0.0}
    )
    assert ambiguous.status == 400
    ambiguous_error = ambiguous.json()
    assert set(ambiguous_error) >= {"error", "detail"}
    assert "multiple template variants" in ambiguous_error["error"]

    chosen = resolve(
        "L3",
        {"cx": 80.0, "cy": 60.0, "lam": 0.5, "phi_deg": 0.0},
        template_version=1,
        template_source="高剂量X线/R01.jpg",
    )
    assert chosen.status == 200
    cc = chosen.json()["candidate"]
    assert cc["template_version"] == 1
    assert cc["template_source"] == "高剂量X线/R01.jpg"

    bad_version = resolve(
        "L3",
        {"cx": 80.0, "cy": 60.0, "lam": 0.5, "phi_deg": 0.0},
        template_version=99,
        template_source="高剂量X线/R01.jpg",
    )
    assert bad_version.status == 400
    assert set(bad_version.json()) >= {"error", "detail"}

    mixed = resolve(
        "L2",
        {
            "cx": 80.0,
            "cy": 60.0,
            "lam": 0.5,
            "phi_deg": 0.0,
            "bbox": [40, 30, 90, 90],
        },
    )
    assert mixed.status == 400
    assert set(mixed.json()) >= {"error", "detail"}

    missing_frame = api.client.post(
        "/api/resolve",
        {
            **base_query,
            "frame": "missing.jpg",
            "vertebra": "L2",
            "candidate": {
                "cx": 80.0,
                "cy": 60.0,
                "lam": 0.5,
                "phi_deg": 0.0,
            },
        },
    )
    assert missing_frame.status == 404
    assert set(missing_frame.json()) >= {"error", "detail"}


def test_save_confirm_delete_missing_and_confirmed_protection(api):
    base = {
        "subject": "0001",
        "series": "低剂量X线序列",
        "frame": "f0001.jpg",
    }
    save_payload = {
        **base,
        "vertebra": "L2",
        "transform": {"cx": 80.0, "cy": 60.0, "lam": 0.5, "phi_deg": 5.0},
        "sign": -1,
    }

    saved = api.client.post("/api/measurements/save", save_payload)
    assert saved.status == 200
    saved_data = saved.json()
    assert saved_data["ok"] is True
    assert saved_data["frame_status"] == "draft"
    measurement = saved_data["measurement"]
    assert measurement["vertebra"] == "L2"
    assert measurement["review_state"] == "draft"
    assert measurement["source"] == "web"
    assert measurement["template_version"] == 1
    assert measurement["template_source"] == "高剂量X线/R01.jpg"
    assert measurement["transform"]["cx"] == pytest.approx(80.0)
    assert measurement["transform"]["lam"] == pytest.approx(0.5)
    assert measurement["edge_score"] is not None
    assert len(measurement["contour"]) == 4
    frame_detail = saved_data["frame"]
    assert frame_detail["width"] == 160
    assert frame_detail["height"] == 120
    record = frame_detail["vertebrae"]["L2"]
    assert record["vertebra"] == "L2"
    assert record["review_state"] == "draft"
    assert record["transform"]["phi_deg"] == pytest.approx(5.0)

    draft_frames = api.client.get(
        "/api/frames",
        {
            "subject": "0001",
            "series": "低剂量X线序列",
            "status": "draft",
        },
    )
    assert draft_frames.status == 200
    assert [row["name"] for row in draft_frames.json()["frames"]] == [
        "f0001.jpg"
    ]

    context = api.client.get("/api/context", base).json()
    assert context["frame_status"] == "draft"
    assert context["annotations"]["L2"]["review_state"] == "draft"
    assert context["frame_detail"]["vertebrae"]["L2"]["vertebra"] == "L2"
    assert "L2" in context["annotations"]
    assert "L2" not in context["unrecorded"]

    confirmed = api.client.post("/api/measurements/confirm", base)
    assert confirmed.status == 200
    confirmed_data = confirmed.json()
    assert confirmed_data["ok"] is True
    assert "L2" in confirmed_data["confirmed"]
    assert (
        confirmed_data["frame"]["vertebrae"]["L2"]["review_state"]
        == "confirmed"
    )
    assert confirmed_data["frame_status"] == "partial"

    # A draft overwrite of a confirmed annotation is rejected with 409.
    conflict = api.client.request(
        "POST",
        "/api/measurements/save",
        json_body=save_payload,
        headers={"Origin": "http://localhost:5173"},
    )
    assert conflict.status == 409
    conflict_data = conflict.json()
    assert set(conflict_data) >= {"error", "detail"}
    assert "confirmed" in conflict_data["error"]
    assert (
        conflict.headers.get("access-control-allow-origin")
        == "http://localhost:5173"
    )

    # Saving review_state=confirmed over an existing confirmed record is also
    # protected unless overwrite_confirmed is explicit.
    reopened_conflict = api.client.post(
        "/api/measurements/save",
        {
            **save_payload,
            "review_state": "confirmed",
            "transform": {
                "cx": 82.0,
                "cy": 62.0,
                "lam": 0.6,
                "phi_deg": 0.0,
            },
        },
    )
    assert reopened_conflict.status == 409
    assert "confirmed" in reopened_conflict.json()["error"]

    reopened = api.client.post(
        "/api/measurements/save",
        {
            **save_payload,
            "review_state": "confirmed",
            "overwrite_confirmed": True,
            "transform": {
                "cx": 82.0,
                "cy": 62.0,
                "lam": 0.6,
                "phi_deg": 0.0,
            },
        },
    )
    assert reopened.status == 200
    reopened_measurement = reopened.json()["measurement"]
    assert reopened_measurement["review_state"] == "confirmed"
    assert reopened_measurement["centroid"][0] == pytest.approx(82.0)

    # Explicit overwrite_confirmed allows demoting back to draft.
    overwritten = api.client.post(
        "/api/measurements/save",
        {**save_payload, "overwrite_confirmed": True},
    )
    assert overwritten.status == 200
    assert overwritten.json()["measurement"]["review_state"] == "draft"

    # Confirm only the listed vertebra.
    confirmed_one = api.client.post(
        "/api/measurements/confirm",
        {**base, "vertebrae": ["L2"]},
    )
    assert confirmed_one.status == 200
    assert confirmed_one.json()["confirmed"] == ["L2"]
    assert (
        confirmed_one.json()["frame"]["vertebrae"]["L2"]["review_state"]
        == "confirmed"
    )

    # Missing records default to confirmed for human/API writes.
    missing = api.client.post(
        "/api/missing",
        {
            **base,
            "vertebra": "L4",
            "reason": "occluded",
            "note": "overlapped",
        },
    )
    assert missing.status == 200
    missing_data = missing.json()
    assert missing_data["ok"] is True
    missing_record = missing_data["frame"]["missing"]["L4"]
    assert missing_record["reason"] == "occluded"
    assert missing_record["note"] == "overlapped"
    assert missing_record["review_state"] == "confirmed"
    assert missing_record["position"] == "missing"
    assert missing_record["direction"] == "missing"
    assert missing_data["frame_status"] == "partial"
    assert "L4" not in missing_data["frame"]["vertebrae"]

    context_with_missing = api.client.get("/api/context", base).json()
    assert context_with_missing["missing"]["L4"]["reason"] == "occluded"
    assert "L4" not in context_with_missing["unrecorded"]
    assert "L4" in context_with_missing["frame_detail"]["missing"]

    missing_conflict = api.client.post(
        "/api/missing",
        {**base, "vertebra": "L4", "review_state": "draft"},
    )
    assert missing_conflict.status == 409
    assert set(missing_conflict.json()) >= {"error", "detail"}

    missing_confirmed_conflict = api.client.post(
        "/api/missing",
        {**base, "vertebra": "L4", "review_state": "confirmed"},
    )
    assert missing_confirmed_conflict.status == 409

    # Deleting confirmed records requires an explicit overwrite flag.
    delete_missing_conflict = api.client.post(
        "/api/measurements/delete",
        {**base, "vertebra": "L4"},
    )
    assert delete_missing_conflict.status == 409
    assert "confirmed" in delete_missing_conflict.json()["error"]

    deleted_missing = api.client.post(
        "/api/measurements/delete",
        {**base, "vertebra": "L4", "overwrite_confirmed": True},
    )
    assert deleted_missing.status == 200
    assert "L4" not in deleted_missing.json()["frame"]["missing"]
    assert deleted_missing.json()["frame_status"] == "partial"

    delete_conflict = api.client.post(
        "/api/measurements/delete",
        {**base, "vertebra": "L2"},
    )
    assert delete_conflict.status == 409
    assert "confirmed" in delete_conflict.json()["error"]

    deleted = api.client.post(
        "/api/measurements/delete",
        {**base, "vertebra": "L2", "overwrite_confirmed": True},
    )
    assert deleted.status == 200
    deleted_data = deleted.json()
    assert deleted_data["frame"]["vertebrae"] == {}
    assert deleted_data["frame"]["missing"] == {}
    assert deleted_data["frame_status"] == "none"

    none_frames = api.client.get(
        "/api/frames",
        {
            "subject": "0001",
            "series": "低剂量X线序列",
            "status": "none",
        },
    )
    assert none_frames.status == 200
    assert {row["name"] for row in none_frames.json()["frames"]} == {
        "f0001.jpg",
        "f0002.jpg",
        "f0003.jpg",
    }


def test_static_spa_fallback_cors_errors_and_traversal(api, monkeypatch):
    index = api.client.get("/")
    assert index.status == 200
    assert index.content_type.startswith("text/html")
    assert index.body.decode("utf-8") == api.index_html

    spa_route = api.client.get("/frames/0001/overview")
    assert spa_route.status == 200
    assert spa_route.content_type.startswith("text/html")
    assert spa_route.body.decode("utf-8") == api.index_html

    asset = api.client.get("/assets/app.js")
    assert asset.status == 200
    assert asset.content_type.startswith("text/javascript")
    assert asset.body.decode("utf-8") == api.app_js

    options = api.client.request(
        "OPTIONS",
        "/api/health",
        headers={
            "Origin": "http://localhost:5173",
            "Access-Control-Request-Method": "POST",
            "Access-Control-Request-Headers": "Content-Type, X-LumbarLabel-Token",
        },
    )
    assert options.status in (200, 204)
    assert (
        options.headers.get("access-control-allow-origin")
        == "http://localhost:5173"
    )
    allow_methods = options.headers.get("access-control-allow-methods", "")
    assert {"GET", "POST", "OPTIONS"} <= {
        item.strip() for item in allow_methods.split(",")
    }
    allow_headers = options.headers.get(
        "access-control-allow-headers", ""
    ).lower()
    assert "content-type" in allow_headers
    assert "x-lumbarlabel-token" in allow_headers
    assert "origin" in options.headers.get("vary", "").lower()

    health = api.client.get(
        "/api/health", {"x": "1"}
    )
    assert "access-control-allow-origin" not in health.headers

    unknown_api = api.client.get("/api/does-not-exist")
    assert unknown_api.status == 404
    assert unknown_api.content_type.startswith("application/json")
    assert set(unknown_api.json()) >= {"error", "detail"}
    assert "spa" not in unknown_api.body.decode("utf-8")

    unknown_post = api.client.post("/api/does-not-exist", {})
    assert unknown_post.status == 404
    assert set(unknown_post.json()) >= {"error", "detail"}

    missing_query = api.client.get("/api/series")
    assert missing_query.status == 400
    assert set(missing_query.json()) >= {"error", "detail"}

    bad_json = api.client.request(
        "POST",
        "/api/resolve",
        raw_body=b"{not valid json",
        headers={"Content-Type": "application/json"},
    )
    assert bad_json.status == 400
    assert set(bad_json.json()) >= {"error", "detail"}

    traversal = api.client.get("/../secret.txt")
    assert traversal.status == 403
    assert traversal.content_type.startswith("application/json")
    assert set(traversal.json()) >= {"error", "detail"}
    assert b"TOP-SECRET" not in traversal.body

    encoded_traversal = api.client.get("/%2e%2e/secret.txt")
    assert encoded_traversal.status == 403
    assert b"TOP-SECRET" not in encoded_traversal.body

    nested_traversal = api.client.get("/assets/../../secret.txt")
    assert nested_traversal.status == 403
    assert b"TOP-SECRET" not in nested_traversal.body

    outside = api.tmp_path / "outside" / "S99"
    _make_image(outside / "low" / "f0001.jpg")
    blocked = api.client.get("/api/series", {"subject": str(outside)})
    assert blocked.status == 400
    blocked_data = blocked.json()
    assert set(blocked_data) >= {"error", "detail"}
    assert "inside data root" in blocked_data["error"]

    relative_blocked = api.client.get(
        "/api/series", {"subject": "../outside/S99"}
    )
    assert relative_blocked.status == 400

    monkeypatch.setenv("LUMBARLABEL_ALLOW_ANY_PATH", "1")
    allowed = api.client.get("/api/series", {"subject": str(outside)})
    assert allowed.status == 200
    assert allowed.json()["subject"] == "S99"
    assert [item["name"] for item in allowed.json()["series"]] == ["low"]


def test_template_select_endpoint_and_conflict_validation(api):
    # L3 has two variants in the fixture: v1 from R01 and v2 from R02.
    response = api.client.post(
        "/api/templates/select",
        {
            "subject": "0001",
            "series": "低剂量X线序列",
            "frame": "f0001.jpg",
            "vertebra": "L3",
            "template_version": 2,
            "template_source": "高剂量X线/R02.jpg",
        },
    )
    assert response.status == 200
    payload = response.json()
    assert payload["ok"] is True
    assert payload["selected"]["version"] == 2
    assert payload["selected"]["source_image"] == "高剂量X线/R02.jpg"
    assert any(
        variant["version"] == 2 and variant["active"]
        for variant in payload["templates"]["L3"]
    )

    # Reloading templates from disk confirms activation persisted.
    session = Session(api.subject)
    active = session.template("L3")
    assert active is not None
    assert active.version == 2
    assert active.source_image == "高剂量X线/R02.jpg"

    error_response = api.client.post(
        "/api/templates/select",
        {
            "subject": "0001",
            "vertebra": "L3",
            "template_version": 99,
            "template_source": "高剂量X线/R02.jpg",
        },
    )
    assert error_response.status == 404
    assert "template variant not found" in error_response.json()["error"]


def test_template_create_update_long_arc_validation_and_delete(api):
    base = {
        "subject": "0001",
        "series": "高剂量X线",
        "frame": "R01.jpg",
        "vertebra": "L1",
    }
    contour = [[20, 20], [60, 20], [80, 20], [80, 80], [20, 80]]
    created = api.client.post(
        "/api/templates",
        {
            **base,
            "contour": contour,
            "arc_indices": [0, 2],
            "long_arc": False,
            "sign": -1,
        },
    )
    assert created.status == 200
    created_data = created.json()
    assert created_data["ok"] is True
    template = created_data["template"]
    assert template["version"] == 1
    assert template["source_image"] == "高剂量X线/R01.jpg"
    assert template["active"] is True
    assert template["sign"] == -1
    assert template["angle_deg"] == pytest.approx(0.0)
    assert template["area_px2"] == pytest.approx(3600.0)
    assert template["centroid"] == [
        pytest.approx(50.0),
        pytest.approx(50.0),
    ]
    assert template["bbox"] == [20.0, 20.0, 80.0, 80.0]
    assert len(template["contour"]) == 5
    assert template["endplate"]["arc_indices"] == [0, 1, 2]
    assert len(template["endplate"]["arc_points"]) == 3
    assert len(created_data["templates"]["L1"]) == 1
    assert created_data["templates"]["L1"][0]["version"] == 1

    # Re-saving the same source variant increments version and keeps one variant.
    updated = api.client.post(
        "/api/templates",
        {
            **base,
            "contour": contour,
            "arc_indices": [0, 2],
            "long_arc": True,
            "sign": 1,
        },
    )
    assert updated.status == 200
    updated_template = updated.json()["template"]
    assert updated_template["version"] == 2
    assert updated_template["source_image"] == "高剂量X线/R01.jpg"
    assert updated_template["sign"] == 1
    assert updated_template["endplate"]["arc_indices"] == [0, 4, 3, 2]
    assert len(updated.json()["templates"]["L1"]) == 1
    assert updated.json()["templates"]["L1"][0]["active"] is True

    session = Session(api.subject)
    assert session.template("L1") is not None
    assert session.template("L1").version == 2
    assert len(session.template_variants_for("L1")) == 1

    # Upload contour / arc validation.
    bad_cases = [
        {"contour": [[0, 0], [10, 0]], "arc_indices": [0, 1]},
        {"contour": [[0, 0], [10, 0], [20, 0]], "arc_indices": [0, 1]},
        {
            "contour": [[0, 0], [10, 10], [0, 10], [10, 0]],
            "arc_indices": [0, 1],
        },
        {"contour": contour, "arc_indices": [0, 9]},
        {"contour": contour, "arc_indices": [1, 1]},
        {"contour": contour, "arc_indices": [0], "sign": 1},
        {"contour": contour, "arc_indices": [0, 1], "sign": 0},
        {
            "contour": [[0, 0], [float("nan"), 0], [0, 10]],
            "arc_indices": [0, 1],
        },
    ]
    for extra in bad_cases:
        response = api.client.post("/api/templates", {**base, **extra})
        assert response.status == 400
        assert set(response.json()) >= {"error", "detail"}

    missing_frame = api.client.post(
        "/api/templates",
        {**base, "frame": "missing.jpg", "contour": contour, "arc_indices": [0, 1]},
    )
    assert missing_frame.status == 404
    assert set(missing_frame.json()) >= {"error", "detail"}

    deleted = api.client.post(
        "/api/templates/delete",
        {
            "subject": "0001",
            "vertebra": "L1",
            "source_image": "高剂量X线/R01.jpg",
        },
    )
    assert deleted.status == 200
    assert deleted.json()["ok"] is True
    assert deleted.json()["deleted"] == "高剂量X线/R01.jpg"
    assert deleted.json()["templates"]["L1"] == []
    assert Session(api.subject).template("L1") is None

    delete_again = api.client.post(
        "/api/templates/delete",
        {
            "subject": "0001",
            "vertebra": "L1",
            "source_image": "高剂量X线/R01.jpg",
        },
    )
    assert delete_again.status == 404
    assert set(delete_again.json()) >= {"error", "detail"}

    # Deleting one L3 variant keeps the other variant active/present.
    delete_l3_v1 = api.client.post(
        "/api/templates/delete",
        {
            "subject": "0001",
            "vertebra": "L3",
            "source_image": "高剂量X线/R01.jpg",
        },
    )
    assert delete_l3_v1.status == 200
    variants = delete_l3_v1.json()["templates"]["L3"]
    assert len(variants) == 1
    assert variants[0]["version"] == 2
    assert variants[0]["source_image"] == "高剂量X线/R02.jpg"
    assert variants[0]["active"] is True


def test_partial_visibility_missing_and_clear(api):
    base = {
        "subject": "0001",
        "series": "低剂量X线序列",
        "frame": "f0001.jpg",
    }
    saved = api.client.post(
        "/api/measurements/save",
        {
            **base,
            "vertebra": "L2",
            "transform": {"cx": 80.0, "cy": 60.0, "lam": 0.5, "phi_deg": 5.0},
            "sign": -1,
            "review_state": "draft",
        },
    )
    assert saved.status == 200
    original = saved.json()["measurement"]

    direction_only = api.client.post(
        "/api/missing",
        {
            **base,
            "vertebra": "L2",
            "position": "measured",
            "direction": "missing",
            "reason": "endplate_not_visible",
            "note": "plate hidden",
            "review_state": "confirmed",
        },
    )
    assert direction_only.status == 200
    data = direction_only.json()
    assert data["ok"] is True
    assert data["kind"] == "direction_only"
    frame = data["frame"]
    assert "L2" in frame["vertebrae"]
    assert "L2" not in frame["missing"]
    measurement = frame["vertebrae"]["L2"]
    assert measurement["position_status"] == "measured"
    assert measurement["direction_status"] == "missing"
    assert measurement["missing_reason"] == "endplate_not_visible"
    assert measurement["missing_note"] == "plate hidden"
    assert measurement["review_state"] == "confirmed"
    assert measurement["contour"] == original["contour"]
    assert measurement["centroid"] == pytest.approx(original["centroid"])
    assert measurement["transform"]["cx"] == pytest.approx(80.0)
    assert data["frame_status"] == "partial"

    no_measurement = api.client.post(
        "/api/missing",
        {
            **base,
            "vertebra": "L5",
            "position": "measured",
            "direction": "missing",
        },
    )
    assert no_measurement.status == 400
    assert set(no_measurement.json()) >= {"error", "detail"}

    # Updating a confirmed measurement\'s missing/direction fields also needs
    # explicit overwrite_confirmed.
    blocked_alias = api.client.post(
        "/api/missing",
        {
            **base,
            "vertebra": "L2",
            "position_status": "measured",
            "direction_status": "not_attempted",
            "reason": "blurred",
            "note": "alias",
        },
    )
    assert blocked_alias.status == 409

    # Alias fields position_status/direction_status are accepted.
    alias = api.client.post(
        "/api/missing",
        {
            **base,
            "vertebra": "L2",
            "position_status": "measured",
            "direction_status": "not_attempted",
            "reason": "blurred",
            "note": "alias",
            "overwrite_confirmed": True,
        },
    )
    assert alias.status == 200
    alias_measurement = alias.json()["frame"]["vertebrae"]["L2"]
    assert alias_measurement["position_status"] == "measured"
    assert alias_measurement["direction_status"] == "not_attempted"
    assert alias_measurement["missing_reason"] == "blurred"
    assert alias_measurement["missing_note"] == "alias"
    # review_state omitted on direction-only update preserves measurement state.
    assert alias_measurement["review_state"] == "confirmed"
    assert alias_measurement["contour"] == original["contour"]

    clear_conflict = api.client.post(
        "/api/missing/clear", {**base, "vertebra": "L2"}
    )
    assert clear_conflict.status == 409

    cleared = api.client.post(
        "/api/missing/clear",
        {**base, "vertebra": "L2", "overwrite_confirmed": True},
    )
    assert cleared.status == 200
    assert cleared.json()["cleared"] is True
    restored = cleared.json()["frame"]["vertebrae"]["L2"]
    assert restored["position_status"] == "measured"
    assert restored["direction_status"] == "measured"
    assert restored["missing_reason"] is None
    assert restored["missing_note"] == ""
    assert restored["contour"] == original["contour"]

    cleared_again = api.client.post(
        "/api/missing/clear", {**base, "vertebra": "L2"}
    )
    assert cleared_again.status == 200
    assert cleared_again.json()["cleared"] is False

    full_missing = api.client.post(
        "/api/missing",
        {
            **base,
            "vertebra": "L4",
            "position": "not_attempted",
            "direction": "not_attempted",
            "reason": "out_of_view",
        },
    )
    assert full_missing.status == 200
    full_data = full_missing.json()
    assert full_data["kind"] == "missing"
    assert "L4" in full_data["frame"]["missing"]
    assert full_data["frame"]["missing"]["L4"]["position"] == "not_attempted"
    assert full_data["frame"]["missing"]["L4"]["direction"] == "not_attempted"
    assert full_data["frame"]["missing"]["L4"]["review_state"] == "confirmed"
    assert full_data["frame_status"] == "partial"

    cleared_missing_conflict = api.client.post(
        "/api/missing/clear", {**base, "vertebra": "L4"}
    )
    assert cleared_missing_conflict.status == 409

    cleared_missing = api.client.post(
        "/api/missing/clear",
        {**base, "vertebra": "L4", "overwrite_confirmed": True},
    )
    assert cleared_missing.status == 200
    assert cleared_missing.json()["cleared"] is True
    assert "L4" not in cleared_missing.json()["frame"]["missing"]

    # Full missing replaces an existing confirmed measurement; still protected.
    removed_conflict = api.client.post(
        "/api/missing",
        {**base, "vertebra": "L2", "position": "missing", "direction": "missing"},
    )
    assert removed_conflict.status == 409

    removed_measurement = api.client.post(
        "/api/missing",
        {
            **base,
            "vertebra": "L2",
            "position": "missing",
            "direction": "missing",
            "overwrite_confirmed": True,
        },
    )
    assert removed_measurement.status == 200
    assert "L2" not in removed_measurement.json()["frame"]["vertebrae"]
    assert "L2" in removed_measurement.json()["frame"]["missing"]
    cleared_full_conflict = api.client.post(
        "/api/missing/clear", {**base, "vertebra": "L2"}
    )
    assert cleared_full_conflict.status == 409
    cleared_full = api.client.post(
        "/api/missing/clear",
        {**base, "vertebra": "L2", "overwrite_confirmed": True},
    )
    assert cleared_full.status == 200
    assert "L2" not in cleared_full.json()["frame"]["missing"]
    assert "L2" not in cleared_full.json()["frame"]["vertebrae"]

    invalid = api.client.post(
        "/api/missing",
        {**base, "vertebra": "L2", "position": "bogus"},
    )
    assert invalid.status == 400


def test_batch_apply_interpolates_to_confirmed_anchor(api):
    base = {
        "subject": "0001",
        "series": "低剂量X线序列",
    }

    seed = api.client.post(
        "/api/measurements/save",
        {
            **base,
            "frame": "f0001.jpg",
            "vertebra": "L2",
            "transform": {"cx": 40.0, "cy": 40.0, "lam": 0.5, "phi_deg": 0.0},
            "review_state": "confirmed",
        },
    )
    assert seed.status == 200
    anchor = api.client.post(
        "/api/measurements/save",
        {
            **base,
            "frame": "f0003.jpg",
            "vertebra": "L2",
            "transform": {"cx": 80.0, "cy": 60.0, "lam": 1.0, "phi_deg": 20.0},
            "review_state": "confirmed",
        },
    )
    assert anchor.status == 200

    result = api.client.post(
        "/api/measurements/batch_apply",
        {
            **base,
            "frame": "f0001.jpg",
            "vertebra": "L2",
            "count": 2,
        },
    )
    assert result.status == 200
    data = result.json()
    assert data["ok"] is True
    assert data["created"] == 1
    assert data["skipped"] == 1
    assert data["failed"] == 0
    assert data["anchors"] == ["f0003.jpg"]
    assert data["targets"] == ["f0002.jpg", "f0003.jpg"]
    current_measurement = data["frame"]["vertebrae"]["L2"]
    assert current_measurement["review_state"] == "confirmed"
    assert current_measurement["transform"]["cx"] == pytest.approx(40.0)

    f0002 = api.client.get(
        "/api/context",
        {**base, "frame": "f0002.jpg"},
    ).json()
    assert f0002["frame_status"] == "draft"
    interpolated = f0002["frame_detail"]["vertebrae"]["L2"]
    assert interpolated["review_state"] == "draft"
    assert interpolated["transform"]["cx"] == pytest.approx(60.0)
    assert interpolated["transform"]["cy"] == pytest.approx(50.0)
    assert interpolated["transform"]["lam"] == pytest.approx(0.75)
    assert interpolated["transform"]["phi_deg"] == pytest.approx(10.0)

    f0003 = api.client.get(
        "/api/context",
        {**base, "frame": "f0003.jpg"},
    ).json()
    assert f0003["frame_detail"]["vertebrae"]["L2"]["review_state"] == "confirmed"
    assert f0003["frame_detail"]["vertebrae"]["L2"]["transform"]["cx"] == pytest.approx(80.0)

    # Re-running skips both the existing draft target and the confirmed anchor.
    rerun = api.client.post(
        "/api/measurements/batch_apply",
        {**base, "frame": "f0001.jpg", "vertebra": "L2", "count": 2},
    )
    assert rerun.status == 200
    assert rerun.json()["created"] == 0
    assert rerun.json()["skipped"] == 2
    assert rerun.json()["failed"] == 0
    assert rerun.json()["anchors"] == ["f0003.jpg"]

    invalid_count = api.client.post(
        "/api/measurements/batch_apply",
        {**base, "frame": "f0001.jpg", "vertebra": "L2", "count": 0},
    )
    assert invalid_count.status == 400
    assert set(invalid_count.json()) >= {"error", "detail"}

    no_template = api.client.post(
        "/api/measurements/batch_apply",
        {**base, "frame": "f0001.jpg", "vertebra": "L1", "count": 1},
    )
    assert no_template.status == 400
    assert set(no_template.json()) >= {"error", "detail"}


def test_carry_previous_frame(api):
    base = {
        "subject": "0001",
        "series": "低剂量X线序列",
    }
    saved = api.client.post(
        "/api/measurements/save",
        {
            **base,
            "frame": "f0001.jpg",
            "vertebra": "L2",
            "transform": {"cx": 70.0, "cy": 55.0, "lam": 0.7, "phi_deg": 8.0},
            "review_state": "confirmed",
        },
    )
    assert saved.status == 200
    missing = api.client.post(
        "/api/missing",
        {**base, "frame": "f0001.jpg", "vertebra": "L5", "reason": "occluded"},
    )
    assert missing.status == 200

    first_frame = api.client.post(
        "/api/measurements/carry",
        {**base, "frame": "f0001.jpg"},
    )
    assert first_frame.status == 200
    first_data = first_frame.json()
    assert first_data["previous_frame"] is None
    assert first_data["copied"] == []
    assert first_data["created"] == 0
    assert first_data["skipped"] == 0

    carried = api.client.post(
        "/api/measurements/carry",
        {**base, "frame": "f0002.jpg"},
    )
    assert carried.status == 200
    data = carried.json()
    assert data["ok"] is True
    assert data["previous_frame"] == "f0001.jpg"
    assert data["copied"] == ["L2"]
    assert data["created"] == 1
    assert data["skipped"] == 0
    assert data["frame_status"] == "draft"
    copied = data["frame"]["vertebrae"]["L2"]
    assert copied["review_state"] == "draft"
    assert copied["source"] == "carry"
    assert copied["transform"]["cx"] == pytest.approx(70.0)
    assert copied["transform"]["lam"] == pytest.approx(0.7)
    assert data["frame"]["missing"] == {}

    # Primary f0001 remains confirmed and its missing record is untouched.
    primary = api.client.get(
        "/api/context", {**base, "frame": "f0001.jpg"}
    ).json()
    assert primary["frame_detail"]["vertebrae"]["L2"]["review_state"] == "confirmed"
    assert "L5" in primary["frame_detail"]["missing"]

    again = api.client.post(
        "/api/measurements/carry",
        {**base, "frame": "f0002.jpg"},
    )
    assert again.status == 200
    assert again.json()["copied"] == []
    assert again.json()["created"] == 0
    assert again.json()["skipped"] == 1


def test_branches_crud_validation_and_context(api):
    query = {"subject": "0001", "series": "低剂量X线序列"}
    initial = api.client.get("/api/branches", query)
    assert initial.status == 200
    assert initial.json() == {
        "subject": "0001",
        "series": "低剂量X线序列",
        "branches": [],
    }

    created = api.client.post(
        "/api/branches",
        {
            **query,
            "action": "flexion",
            "phase": "outbound",
            "start": "f0001",
            "end": "f0003",
        },
    )
    assert created.status == 200
    created_data = created.json()
    assert created_data["ok"] is True
    assert created_data["index"] == 0
    assert created_data["created"] is True
    branch = created_data["branches"][0]
    assert branch["action"] == "flexion"
    assert branch["phase"] == "outbound"
    assert branch["start"] == "f0001"
    assert branch["end"] == "f0003"
    assert branch["label"] == "前屈去程"
    assert created_data["branch"] == branch

    second = api.client.post(
        "/api/branches",
        {
            **query,
            "action": "extension",
            "phase": "return",
            "start": "f0001.jpg",
            "end": "f0002.jpg",
        },
    )
    assert second.status == 200
    assert second.json()["index"] == 1
    assert len(second.json()["branches"]) == 2
    assert second.json()["branches"][1]["start"] == "f0001"
    assert second.json()["branches"][1]["end"] == "f0002"
    assert second.json()["branches"][1]["label"] == "后伸回程"

    listed = api.client.get("/api/branches", query)
    assert listed.status == 200
    assert len(listed.json()["branches"]) == 2

    context = api.client.get(
        "/api/context",
        {**query, "frame": "f0002.jpg"},
    ).json()
    assert len(context["branches"]) == 2
    assert len(context["active_branches"]) == 2

    updated = api.client.post(
        "/api/branches",
        {
            **query,
            "action": "neutral",
            "phase": "whole",
            "start": "f0003",
            "end": "f0001",
            "index": 0,
        },
    )
    assert updated.status == 200
    assert updated.json()["created"] is False
    assert updated.json()["branch"]["label"] == "中立整体"
    assert updated.json()["branch"]["start"] == "f0001"
    assert updated.json()["branch"]["end"] == "f0003"
    assert len(updated.json()["branches"]) == 2

    for bad_payload in (
        {"action": "bogus", "phase": "outbound", "start": "f0001", "end": "f0002"},
        {"action": "flexion", "phase": "bogus", "start": "f0001", "end": "f0002"},
        {"action": "flexion", "phase": "outbound", "start": "missing", "end": "f0002"},
    ):
        bad = api.client.post("/api/branches", {**query, **bad_payload})
        assert bad.status == 400
        assert set(bad.json()) >= {"error", "detail"}

    bad_update = api.client.post(
        "/api/branches",
        {
            **query,
            "action": "flexion",
            "phase": "outbound",
            "start": "f0001",
            "end": "f0002",
            "index": 99,
        },
    )
    assert bad_update.status == 404

    deleted = api.client.post(
        "/api/branches/delete", {**query, "index": 0}
    )
    assert deleted.status == 200
    assert len(deleted.json()["branches"]) == 1
    assert deleted.json()["branches"][0]["action"] == "extension"
    assert deleted.json()["deleted"]["label"] == "中立整体"

    bad_delete = api.client.post(
        "/api/branches/delete", {**query, "index": 5}
    )
    assert bad_delete.status == 404
    assert len(api.client.get("/api/branches", query).json()["branches"]) == 1


def test_qc_and_export_zip_endpoints(api):
    base = {
        "subject": "0001",
        "series": "低剂量X线序列",
    }
    initial_qc = api.client.get("/api/qc", {"subject": "0001"})
    assert initial_qc.status == 200
    assert initial_qc.json() == {
        "subject": "0001",
        "count": 0,
        "total": 0,
        "truncated": False,
        "issues": [],
    }

    assert api.client.post(
        "/api/measurements/save",
        {
            **base,
            "frame": "f0001.jpg",
            "vertebra": "L2",
            "transform": {"cx": 70.0, "cy": 60.0, "lam": 0.5, "phi_deg": 0.0},
            "review_state": "confirmed",
        },
    ).status == 200
    assert api.client.post(
        "/api/measurements/save",
        {
            **base,
            "frame": "f0002.jpg",
            "vertebra": "L2",
            "transform": {"cx": 70.0, "cy": 60.0, "lam": 0.5, "phi_deg": 60.0},
            "review_state": "confirmed",
        },
    ).status == 200
    assert api.client.post(
        "/api/missing",
        {**base, "frame": "f0001.jpg", "vertebra": "L4", "reason": "occluded"},
    ).status == 200
    assert api.client.post(
        "/api/branches",
        {
            **base,
            "action": "flexion",
            "phase": "outbound",
            "start": "f0001",
            "end": "f0002",
        },
    ).status == 200

    qc = api.client.get("/api/qc", {"subject": "0001", "limit": 100})
    assert qc.status == 200
    qc_data = qc.json()
    assert qc_data["subject"] == "0001"
    assert qc_data["count"] >= 1
    assert len(qc_data["issues"]) == qc_data["count"]
    angle_issue = next(
        issue
        for issue in qc_data["issues"]
        if issue["kind"] == "angle_jump"
        and issue["frame"] == "f0002.jpg"
        and issue["vertebra"] == "L2"
    )
    assert set(angle_issue) >= {
        "series",
        "frame",
        "vertebra",
        "kind",
        "value",
        "reference",
        "message",
    }
    assert angle_issue["value"] == pytest.approx(60.0, abs=1e-3)

    limited = api.client.get("/api/qc", {"subject": "0001", "limit": 1})
    assert limited.status == 200
    assert limited.json()["count"] == qc_data["count"]
    assert limited.json()["total"] == qc_data["count"]
    assert limited.json()["truncated"] == (qc_data["total"] > 1)
    assert len(limited.json()["issues"]) == 1

    bad_limit = api.client.get("/api/qc", {"subject": "0001", "limit": 0})
    assert bad_limit.status == 400

    def get_export(fmt: str):
        expected_names = {
            "csv": "0001_measurements.csv.zip",
            "labelme": "0001_labelme.zip",
            "branches": "0001_branches.csv.zip",
            "all": "0001_all.zip",
        }
        response = api.client.get(
            "/api/export", {"subject": "0001", "format": fmt}
        )
        assert response.status == 200
        assert response.content_type == "application/zip"
        assert (
            response.headers.get("content-disposition")
            == f'attachment; filename="{expected_names[fmt]}"'
        )
        archive = zipfile.ZipFile(io.BytesIO(response.body))
        return archive

    csv_zip = get_export("csv")
    assert csv_zip.namelist() == ["annotations.csv"]
    csv_text = csv_zip.read("annotations.csv").decode("utf-8-sig")
    assert "L2" in csv_text
    assert "L4" in csv_text

    labelme_zip = get_export("labelme")
    labelme_names = set(labelme_zip.namelist())
    assert "labelme/低剂量X线序列/f0001.json" in labelme_names
    assert "labelme/低剂量X线序列/f0002.json" in labelme_names
    labelme_doc = json.loads(
        labelme_zip.read("labelme/低剂量X线序列/f0001.json").decode("utf-8")
    )
    assert labelme_doc["flags"]["missing_L4"] is True

    branch_zip = get_export("branches")
    assert set(branch_zip.namelist()) == {"branches.csv", "branch_u.csv"}
    branch_text = branch_zip.read("branch_u.csv").decode("utf-8-sig")
    assert "flexion" in branch_text

    all_zip = get_export("all")
    all_names = set(all_zip.namelist())
    assert {
        "annotations.csv",
        "branches.csv",
        "branch_u.csv",
        "summary.json",
    } <= all_names
    assert any(name.startswith("labelme/") for name in all_names)
    summary_doc = json.loads(all_zip.read("summary.json").decode("utf-8"))
    assert summary_doc["subject"] == "0001"
    assert summary_doc["frames"]["total"] == 5
    assert summary_doc["measurements"]["total"] == 2
    assert summary_doc["missing"]["total"] == 1
    assert summary_doc["branches"]["total"] == 1
    assert summary_doc["branches"]["u_rows"] == 2

    bad_format = api.client.get(
        "/api/export", {"subject": "0001", "format": "bogus"}
    )
    assert bad_format.status == 400
    assert set(bad_format.json()) >= {"error", "detail"}


def test_repeats_isolation_context_compare_and_aggregate(api):
    base = {
        "subject": "0001",
        "series": "低剂量X线序列",
        "frame": "f0001.jpg",
    }
    primary_save = api.client.post(
        "/api/measurements/save",
        {
            **base,
            "vertebra": "L2",
            "transform": {"cx": 80.0, "cy": 60.0, "lam": 0.5, "phi_deg": 0.0},
            "review_state": "draft",
        },
    )
    assert primary_save.status == 200
    assert primary_save.json()["active_repeat"] is None
    assert primary_save.json()["repeat_ids"] == []

    initial_repeats = api.client.get(
        "/api/repeats", {**base}
    )
    assert initial_repeats.status == 200
    assert initial_repeats.json() == {
        "subject": "0001",
        "series": "低剂量X线序列",
        "frame": "f0001.jpg",
        "repeat_ids": [],
    }

    repeat_save = api.client.post(
        "/api/measurements/save",
        {
            **base,
            "vertebra": "L2",
            "transform": {"cx": 95.0, "cy": 60.0, "lam": 0.6, "phi_deg": 0.0},
            "review_state": "draft",
            "repeat": "R2",
        },
    )
    assert repeat_save.status == 200
    repeat_save_data = repeat_save.json()
    assert repeat_save_data["active_repeat"] == "R2"
    assert repeat_save_data["repeat_ids"] == ["R2"]
    repeat_l2 = repeat_save_data["frame"]["vertebrae"]["L2"]
    assert repeat_l2["centroid"][0] == pytest.approx(95.0)

    repeats_list = api.client.get("/api/repeats", {**base})
    assert repeats_list.json()["repeat_ids"] == ["R2"]

    primary_ctx = api.client.get("/api/context", {**base}).json()
    assert primary_ctx["active_repeat"] is None
    assert primary_ctx["repeat_ids"] == ["R2"]
    assert primary_ctx["frame_detail"]["vertebrae"]["L2"]["centroid"][0] == pytest.approx(80.0)
    assert primary_ctx["annotations"]["L2"]["transform"]["cx"] == pytest.approx(80.0)

    repeat_ctx = api.client.get(
        "/api/context", {**base, "repeat": "R2"}
    ).json()
    assert repeat_ctx["active_repeat"] == "R2"
    assert repeat_ctx["repeat_ids"] == ["R2"]
    assert repeat_ctx["frame_detail"]["vertebrae"]["L2"]["centroid"][0] == pytest.approx(95.0)

    image_with_repeat = api.client.get(
        "/api/image",
        {
            **base,
            "mode": "display",
            "invert": "0",
            "repeat": "R2",
        },
    )
    assert image_with_repeat.status == 200
    assert image_with_repeat.content_type == "image/png"
    with Image.open(io.BytesIO(image_with_repeat.body)) as image:
        assert image.size == (160, 120)

    repeat_direction = api.client.post(
        "/api/missing",
        {
            **base,
            "vertebra": "L2",
            "position": "measured",
            "direction": "missing",
            "reason": "blurred",
            "note": "repeat partial",
            "repeat": "R2",
        },
    )
    assert repeat_direction.status == 200
    assert repeat_direction.json()["active_repeat"] == "R2"
    partial = repeat_direction.json()["frame"]["vertebrae"]["L2"]
    assert partial["direction_status"] == "missing"
    assert partial["position_status"] == "measured"
    assert partial["centroid"][0] == pytest.approx(95.0)
    primary_after_partial = api.client.get("/api/context", {**base}).json()
    assert (
        primary_after_partial["frame_detail"]["vertebrae"]["L2"]["direction_status"]
        == "measured"
    )

    repeat_clear = api.client.post(
        "/api/missing/clear",
        {**base, "vertebra": "L2", "repeat": "R2"},
    )
    assert repeat_clear.status == 200
    restored = repeat_clear.json()["frame"]["vertebrae"]["L2"]
    assert restored["direction_status"] == "measured"
    assert restored["missing_reason"] is None
    assert restored["centroid"][0] == pytest.approx(95.0)

    repeat_missing = api.client.post(
        "/api/missing",
        {
            **base,
            "vertebra": "L4",
            "reason": "occluded",
            "repeat": "R2",
        },
    )
    assert repeat_missing.status == 200
    assert "L4" in repeat_missing.json()["frame"]["missing"]
    primary_after_missing = api.client.get("/api/context", {**base}).json()
    assert "L4" not in primary_after_missing["frame_detail"]["missing"]

    repeat_delete_missing = api.client.post(
        "/api/measurements/delete",
        {**base, "vertebra": "L4", "repeat": "R2", "overwrite_confirmed": True},
    )
    assert repeat_delete_missing.status == 200
    assert "L4" not in repeat_delete_missing.json()["frame"]["missing"]

    repeat_confirm = api.client.post(
        "/api/measurements/confirm",
        {**base, "vertebrae": ["L2"], "repeat": "R2"},
    )
    assert repeat_confirm.status == 200
    assert repeat_confirm.json()["active_repeat"] == "R2"
    assert repeat_confirm.json()["frame"]["vertebrae"]["L2"]["review_state"] == "confirmed"
    primary_after_confirm = api.client.get("/api/context", {**base}).json()
    assert (
        primary_after_confirm["frame_detail"]["vertebrae"]["L2"]["review_state"]
        == "draft"
    )

    compare = api.client.get(
        "/api/repeats/compare",
        {**base, "repeat": "R2"},
    )
    assert compare.status == 200
    compare_data = compare.json()
    assert compare_data["summary"]["n"] == 1
    assert compare_data["summary"]["mean_distance_px"] == pytest.approx(15.0)
    row = next(row for row in compare_data["rows"] if row["vertebra"] == "L2")
    assert row["status"] == "both"
    assert row["distance_px"] == pytest.approx(15.0)
    assert row["area_ratio"] == pytest.approx(1.44)
    assert row["angle_diff_deg"] == pytest.approx(0.0)

    missing_repeat_compare = api.client.get(
        "/api/repeats/compare",
        {**base, "repeat": "R99"},
    )
    assert missing_repeat_compare.status == 404
    assert set(missing_repeat_compare.json()) >= {"error", "detail"}

    aggregate = api.client.get("/api/repeats/aggregate", {"subject": "0001"})
    assert aggregate.status == 200
    aggregate_data = aggregate.json()
    assert aggregate_data["summary"]["frames"] == 1
    assert aggregate_data["summary"]["repeats"] == 1
    assert aggregate_data["summary"]["pairs"] == 1
    assert aggregate_data["summary"]["distance"]["mean"] == pytest.approx(15.0)
    assert aggregate_data["by_vertebra"]["L2"]["angle"]["mean"] == pytest.approx(0.0)
    assert len(aggregate_data["rows"]) == 1
    assert aggregate_data["rows"][0]["repeat"] == "R2"
    assert aggregate_data["rows"][0]["frame"] == "f0001.jpg"



def test_api_token_auth_header_query_health_and_no_log(
    api, monkeypatch, caplog
):
    token = "test-secret-token-123456"
    monkeypatch.setenv("LUMBARLABEL_API_TOKEN", token)
    caplog.set_level(logging.DEBUG, logger="lumbarlabel.api")

    # Health stays open without/with wrong token.
    health = api.client.get("/api/health")
    assert health.status == 200
    assert health.json()["ok"] is True
    health_wrong = api.client.get("/api/health", {"token": "wrong-token"})
    assert health_wrong.status == 200

    base = {
        "subject": "0001",
        "series": "低剂量X线序列",
        "frame": "f0001.jpg",
    }

    # Missing token -> 401 JSON on API endpoints.
    unauthorized = api.client.get("/api/subjects")
    assert unauthorized.status == 401
    unauthorized_data = unauthorized.json()
    assert unauthorized_data["error"] == "unauthorized"
    assert unauthorized_data["detail"]
    assert token not in unauthorized.body.decode("utf-8")
    assert "access-control-allow-origin" not in unauthorized.headers

    unauthorized_with_origin = api.client.request(
        "GET",
        "/api/subjects",
        headers={"Origin": "http://localhost:5173"},
    )
    assert unauthorized_with_origin.status == 401
    assert (
        unauthorized_with_origin.headers.get("access-control-allow-origin")
        == "http://localhost:5173"
    )
    assert "origin" in unauthorized_with_origin.headers.get("vary", "").lower()

    # Wrong header / wrong query token -> 401.
    wrong_header = api.client.request(
        "GET",
        "/api/subjects",
        headers={"X-LumbarLabel-Token": "wrong-token"},
    )
    assert wrong_header.status == 401
    assert wrong_header.json()["error"] == "unauthorized"
    wrong_query = api.client.get("/api/subjects", {"token": "wrong-token"})
    assert wrong_query.status == 401
    assert wrong_query.json()["error"] == "unauthorized"

    # Unauthorized POST is rejected before body validation/processing.
    unauthorized_post = api.client.request(
        "POST",
        "/api/measurements/confirm",
        raw_body=b"{}",
        headers={"Content-Type": "application/json"},
    )
    assert unauthorized_post.status == 401
    assert unauthorized_post.json()["error"] == "unauthorized"

    # Valid header token works for JSON GET and POST.
    subjects = api.client.request(
        "GET",
        "/api/subjects",
        headers={"X-LumbarLabel-Token": token},
    )
    assert subjects.status == 200
    assert subjects.json()["subjects"][0]["name"] == "0001"

    context = api.client.request(
        "GET",
        "/api/context?" + urlencode(base),
        headers={"X-LumbarLabel-Token": token},
    )
    assert context.status == 200
    assert context.json()["frame"] == "f0001.jpg"

    # Valid query token works for image and export downloads.
    raw_image = api.client.get(
        "/api/image",
        {**base, "mode": "raw", "token": token},
    )
    assert raw_image.status == 200
    assert raw_image.content_type == "image/jpeg"
    assert raw_image.body == (api.low / "f0001.jpg").read_bytes()

    export_zip = api.client.get(
        "/api/export",
        {"subject": "0001", "format": "csv", "token": token},
    )
    assert export_zip.status == 200
    assert export_zip.content_type == "application/zip"
    assert zipfile.is_zipfile(io.BytesIO(export_zip.body))

    # Query token also works for JSON POST and header token for save.
    saved = api.client.request(
        "POST",
        "/api/measurements/save?token=" + token,
        json_body={
            **base,
            "vertebra": "L2",
            "transform": {
                "cx": 80.0,
                "cy": 60.0,
                "lam": 0.5,
                "phi_deg": 0.0,
            },
            "review_state": "draft",
        },
    )
    assert saved.status == 200
    assert saved.json()["measurement"]["vertebra"] == "L2"

    confirmed = api.client.request(
        "POST",
        "/api/measurements/confirm",
        json_body={**base, "vertebrae": ["L2"]},
        headers={"X-LumbarLabel-Token": token},
    )
    assert confirmed.status == 200
    assert (
        confirmed.json()["frame"]["vertebrae"]["L2"]["review_state"]
        == "confirmed"
    )

    # Token value must never appear in request logs (query token redacted).
    assert token not in caplog.text
    assert "<redacted>" in caplog.text

    # Empty env value disables auth.
    monkeypatch.setenv("LUMBARLABEL_API_TOKEN", "")
    open_again = api.client.get("/api/subjects")
    assert open_again.status == 200


def test_cors_origin_policy_and_preflight(api):
    allowed_origins = [
        "http://localhost:5173",
        "http://127.0.0.1:8765",
        "http://localhost",
        "http://127.0.0.1",
        "http://tauri.localhost",
        "https://tauri.localhost",
        "tauri://localhost",
    ]
    for origin in allowed_origins:
        response = api.client.request(
            "GET", "/api/health", headers={"Origin": origin}
        )
        assert response.status == 200
        assert response.headers.get("access-control-allow-origin") == origin
        assert "origin" in response.headers.get("vary", "").lower()

    disallowed_origins = [
        "https://evil.example",
        "http://localhost.evil.com",
        "http://127.0.0.1.evil.com:5173",
        "https://localhost:5173",
        "http://localhost:99999",
        "null",
    ]
    for origin in disallowed_origins:
        response = api.client.request(
            "GET", "/api/subjects", headers={"Origin": origin}
        )
        assert response.status == 200
        assert "access-control-allow-origin" not in response.headers
        assert "origin" in response.headers.get("vary", "").lower()

    no_origin = api.client.get("/api/health")
    assert "access-control-allow-origin" not in no_origin.headers
    assert "origin" in no_origin.headers.get("vary", "").lower()

    preflight = api.client.request(
        "OPTIONS",
        "/api/measurements/save",
        headers={
            "Origin": "http://127.0.0.1:5173",
            "Access-Control-Request-Method": "POST",
            "Access-Control-Request-Headers": "content-type, x-lumbarlabel-token",
        },
    )
    assert preflight.status in (200, 204)
    assert (
        preflight.headers.get("access-control-allow-origin")
        == "http://127.0.0.1:5173"
    )
    methods = {
        item.strip()
        for item in preflight.headers.get(
            "access-control-allow-methods", ""
        ).split(",")
    }
    assert {"GET", "POST", "OPTIONS"} <= methods
    allow_headers = preflight.headers.get(
        "access-control-allow-headers", ""
    ).lower()
    assert "content-type" in allow_headers
    assert "x-lumbarlabel-token" in allow_headers
    assert "origin" in preflight.headers.get("vary", "").lower()

    bad_preflight = api.client.request(
        "OPTIONS",
        "/api/measurements/save",
        headers={
            "Origin": "https://evil.example",
            "Access-Control-Request-Method": "POST",
            "Access-Control-Request-Headers": "content-type",
        },
    )
    assert bad_preflight.status in (200, 204)
    assert "access-control-allow-origin" not in bad_preflight.headers
    assert "origin" in bad_preflight.headers.get("vary", "").lower()

    static_allowed = api.client.request(
        "GET", "/", headers={"Origin": "http://localhost:5173"}
    )
    assert static_allowed.status == 200
    assert (
        static_allowed.headers.get("access-control-allow-origin")
        == "http://localhost:5173"
    )


def test_repeat_batch_apply_isolation(api):
    base = {"subject": "0001", "series": "低剂量X线序列"}

    # Primary annotations differ on every frame and must remain untouched.
    assert api.client.post(
        "/api/measurements/save",
        {
            **base,
            "frame": "f0001.jpg",
            "vertebra": "L2",
            "transform": {"cx": 10.0, "cy": 10.0, "lam": 0.4, "phi_deg": 0.0},
            "review_state": "confirmed",
        },
    ).status == 200
    assert api.client.post(
        "/api/measurements/save",
        {
            **base,
            "frame": "f0002.jpg",
            "vertebra": "L2",
            "transform": {"cx": 15.0, "cy": 15.0, "lam": 0.45, "phi_deg": 0.0},
            "review_state": "confirmed",
        },
    ).status == 200

    # Repeat R2 seed on f0001 and confirmed anchor on f0003.
    assert api.client.post(
        "/api/measurements/save",
        {
            **base,
            "frame": "f0001.jpg",
            "vertebra": "L2",
            "transform": {"cx": 40.0, "cy": 40.0, "lam": 0.5, "phi_deg": 0.0},
            "review_state": "confirmed",
            "repeat": "R2",
        },
    ).status == 200
    assert api.client.post(
        "/api/measurements/save",
        {
            **base,
            "frame": "f0003.jpg",
            "vertebra": "L2",
            "transform": {"cx": 80.0, "cy": 60.0, "lam": 1.0, "phi_deg": 20.0},
            "review_state": "confirmed",
            "repeat": "R2",
        },
    ).status == 200

    result = api.client.post(
        "/api/measurements/batch_apply",
        {
            **base,
            "frame": "f0001.jpg",
            "vertebra": "L2",
            "count": 2,
            "repeat": "R2",
        },
    )
    assert result.status == 200
    data = result.json()
    assert data["active_repeat"] == "R2"
    assert data["repeat_ids"] == ["R2"]
    assert data["created"] == 1
    assert data["skipped"] == 1
    assert data["failed"] == 0
    assert data["anchors"] == ["f0003.jpg"]
    assert data["targets"] == ["f0002.jpg", "f0003.jpg"]
    assert data["frame"]["vertebrae"]["L2"]["transform"]["cx"] == pytest.approx(40.0)

    repeat_f0002 = api.client.get(
        "/api/context",
        {**base, "frame": "f0002.jpg", "repeat": "R2"},
    ).json()
    assert repeat_f0002["active_repeat"] == "R2"
    repeat_l2 = repeat_f0002["frame_detail"]["vertebrae"]["L2"]
    assert repeat_l2["review_state"] == "draft"
    assert repeat_l2["transform"]["cx"] == pytest.approx(60.0)
    assert repeat_l2["transform"]["cy"] == pytest.approx(50.0)
    assert repeat_l2["transform"]["lam"] == pytest.approx(0.75)
    assert repeat_l2["transform"]["phi_deg"] == pytest.approx(10.0)

    # Primary f0002 kept its own confirmed annotation and was not overwritten.
    primary_f0002 = api.client.get(
        "/api/context", {**base, "frame": "f0002.jpg"}
    ).json()
    primary_l2 = primary_f0002["frame_detail"]["vertebrae"]["L2"]
    assert primary_l2["review_state"] == "confirmed"
    assert primary_l2["centroid"][0] == pytest.approx(15.0)
    assert primary_l2["transform"]["cx"] == pytest.approx(15.0)

    primary_f0001 = api.client.get(
        "/api/context", {**base, "frame": "f0001.jpg"}
    ).json()
    assert (
        primary_f0001["frame_detail"]["vertebrae"]["L2"]["transform"]["cx"]
        == pytest.approx(10.0)
    )
    primary_f0003 = api.client.get(
        "/api/context", {**base, "frame": "f0003.jpg"}
    ).json()
    assert "L2" not in primary_f0003["frame_detail"]["vertebrae"]

    repeat_f0003 = api.client.get(
        "/api/context",
        {**base, "frame": "f0003.jpg", "repeat": "R2"},
    ).json()
    assert (
        repeat_f0003["frame_detail"]["vertebrae"]["L2"]["review_state"]
        == "confirmed"
    )
    assert (
        repeat_f0003["frame_detail"]["vertebrae"]["L2"]["transform"]["cx"]
        == pytest.approx(80.0)
    )


def test_repeat_carry_isolation(api):
    base = {"subject": "0001", "series": "低剂量X线序列"}

    # Different primary and repeat previous-frame measurements.
    assert api.client.post(
        "/api/measurements/save",
        {
            **base,
            "frame": "f0001.jpg",
            "vertebra": "L2",
            "transform": {"cx": 20.0, "cy": 20.0, "lam": 0.4, "phi_deg": 0.0},
            "review_state": "confirmed",
        },
    ).status == 200
    assert api.client.post(
        "/api/measurements/save",
        {
            **base,
            "frame": "f0001.jpg",
            "vertebra": "L2",
            "transform": {"cx": 70.0, "cy": 50.0, "lam": 0.7, "phi_deg": 5.0},
            "review_state": "confirmed",
            "repeat": "R2",
        },
    ).status == 200
    # Primary target has an annotation; repeat target is empty.
    assert api.client.post(
        "/api/measurements/save",
        {
            **base,
            "frame": "f0002.jpg",
            "vertebra": "L2",
            "transform": {"cx": 30.0, "cy": 30.0, "lam": 0.45, "phi_deg": 0.0},
            "review_state": "confirmed",
        },
    ).status == 200

    carried = api.client.post(
        "/api/measurements/carry",
        {**base, "frame": "f0002.jpg", "repeat": "R2"},
    )
    assert carried.status == 200
    data = carried.json()
    assert data["active_repeat"] == "R2"
    assert data["repeat_ids"] == ["R2"]
    assert data["previous_frame"] == "f0001.jpg"
    assert data["copied"] == ["L2"]
    assert data["created"] == 1
    assert data["skipped"] == 0
    copied_l2 = data["frame"]["vertebrae"]["L2"]
    assert copied_l2["review_state"] == "draft"
    assert copied_l2["source"] == "carry"
    assert copied_l2["transform"]["cx"] == pytest.approx(70.0)
    assert copied_l2["transform"]["cy"] == pytest.approx(50.0)
    assert copied_l2["transform"]["lam"] == pytest.approx(0.7)

    repeat_target = api.client.get(
        "/api/context",
        {**base, "frame": "f0002.jpg", "repeat": "R2"},
    ).json()
    assert repeat_target["active_repeat"] == "R2"
    assert repeat_target["repeat_ids"] == ["R2"]
    repeat_l2 = repeat_target["frame_detail"]["vertebrae"]["L2"]
    assert repeat_l2["review_state"] == "draft"
    assert repeat_l2["source"] == "carry"
    assert repeat_l2["transform"]["cx"] == pytest.approx(70.0)

    primary_target = api.client.get(
        "/api/context", {**base, "frame": "f0002.jpg"}
    ).json()
    primary_l2 = primary_target["frame_detail"]["vertebrae"]["L2"]
    assert primary_l2["review_state"] == "confirmed"
    assert primary_l2["transform"]["cx"] == pytest.approx(30.0)

    primary_previous = api.client.get(
        "/api/context", {**base, "frame": "f0001.jpg"}
    ).json()
    assert (
        primary_previous["frame_detail"]["vertebrae"]["L2"]["transform"]["cx"]
        == pytest.approx(20.0)
    )

    again = api.client.post(
        "/api/measurements/carry",
        {**base, "frame": "f0002.jpg", "repeat": "R2"},
    )
    assert again.status == 200
    assert again.json()["copied"] == []
    assert again.json()["created"] == 0
    assert again.json()["skipped"] == 1


def test_history_undo_redo_frame_mutations_and_batch(api):
    base = {"subject": "0001", "series": "低剂量X线序列"}
    initial = api.client.get("/api/history", {"subject": "0001"})
    assert initial.status == 200
    assert initial.json()["can_undo"] is False
    assert initial.json()["can_redo"] is False

    empty_undo = api.client.post("/api/history/undo", {"subject": "0001"})
    assert empty_undo.status == 409

    saved = api.client.post(
        "/api/measurements/save",
        {
            **base,
            "frame": "f0001.jpg",
            "vertebra": "L2",
            "transform": {"cx": 80.0, "cy": 60.0, "lam": 0.5, "phi_deg": 0.0},
            "review_state": "draft",
        },
    )
    assert saved.status == 200
    ctx = api.client.get("/api/context", {**base, "frame": "f0001.jpg"}).json()
    assert ctx["history"]["can_undo"] is True
    assert ctx["history"]["undo_label"] == "保存 L2"

    undone = api.client.post("/api/history/undo", {"subject": "0001"})
    assert undone.status == 200
    assert undone.json()["action"] == "保存 L2"
    assert undone.json()["history"]["can_redo"] is True
    ctx_after_undo = api.client.get(
        "/api/context", {**base, "frame": "f0001.jpg"}
    ).json()
    assert ctx_after_undo["frame_detail"]["vertebrae"] == {}
    assert ctx_after_undo["frame_status"] == "none"
    frame_file = api.subject / ".anno" / "frames" / "低剂量X线序列__f0001.json"
    assert not frame_file.exists()

    redone = api.client.post("/api/history/redo", {"subject": "0001"})
    assert redone.status == 200
    assert redone.json()["action"] == "保存 L2"
    ctx_after_redo = api.client.get(
        "/api/context", {**base, "frame": "f0001.jpg"}
    ).json()
    assert "L2" in ctx_after_redo["frame_detail"]["vertebrae"]
    assert ctx_after_redo["frame_status"] == "draft"

    # Batch apply touches multiple frame files; undo/redo restores them all.
    batch = api.client.post(
        "/api/measurements/batch_apply",
        {**base, "frame": "f0001.jpg", "vertebra": "L2", "count": 2},
    )
    assert batch.status == 200
    assert batch.json()["created"] == 2
    f2 = api.client.get("/api/context", {**base, "frame": "f0002.jpg"}).json()
    f3 = api.client.get("/api/context", {**base, "frame": "f0003.jpg"}).json()
    assert "L2" in f2["frame_detail"]["vertebrae"]
    assert "L2" in f3["frame_detail"]["vertebrae"]

    undo_batch = api.client.post("/api/history/undo", {"subject": "0001"})
    assert undo_batch.status == 200
    assert undo_batch.json()["action"] == "批量应用 L2"
    f2_after = api.client.get("/api/context", {**base, "frame": "f0002.jpg"}).json()
    f3_after = api.client.get("/api/context", {**base, "frame": "f0003.jpg"}).json()
    assert f2_after["frame_detail"]["vertebrae"] == {}
    assert f3_after["frame_detail"]["vertebrae"] == {}

    redo_batch = api.client.post("/api/history/redo", {"subject": "0001"})
    assert redo_batch.status == 200
    f2_redo = api.client.get("/api/context", {**base, "frame": "f0002.jpg"}).json()
    assert "L2" in f2_redo["frame_detail"]["vertebrae"]

    # Undo a confirmed deletion restores the confirmed record.
    confirm = api.client.post("/api/measurements/confirm", {**base, "frame": "f0001.jpg"})
    assert confirm.status == 200
    deleted = api.client.post(
        "/api/measurements/delete",
        {**base, "frame": "f0001.jpg", "vertebra": "L2", "overwrite_confirmed": True},
    )
    assert deleted.status == 200
    assert deleted.json()["frame"]["vertebrae"] == {}
    undo_delete = api.client.post("/api/history/undo", {"subject": "0001"})
    assert undo_delete.status == 200
    restored = api.client.get(
        "/api/context", {**base, "frame": "f0001.jpg"}
    ).json()
    assert restored["frame_detail"]["vertebrae"]["L2"]["review_state"] == "confirmed"


def test_history_undo_template_branch_and_repeat_delete(api):
    # Template creation and selection undo/redo.
    contour = [[20, 20], [70, 20], [70, 80], [20, 80]]
    created = api.client.post(
        "/api/templates",
        {
            "subject": "0001",
            "series": "高剂量X线",
            "frame": "R01.jpg",
            "vertebra": "L1",
            "contour": contour,
            "arc_indices": [0, 1],
            "sign": 1,
        },
    )
    assert created.status == 200
    undo_template = api.client.post("/api/history/undo", {"subject": "0001"})
    assert undo_template.status == 200
    assert undo_template.json()["action"] == "保存 L1 模板"
    ctx = api.client.get(
        "/api/context",
        {"subject": "0001", "series": "高剂量X线", "frame": "R01.jpg"},
    ).json()
    assert ctx["templates"]["L1"] == []
    redo_template = api.client.post("/api/history/redo", {"subject": "0001"})
    assert redo_template.status == 200
    ctx = api.client.get(
        "/api/context",
        {"subject": "0001", "series": "高剂量X线", "frame": "R01.jpg"},
    ).json()
    assert len(ctx["templates"]["L1"]) == 1

    selected = api.client.post(
        "/api/templates/select",
        {
            "subject": "0001",
            "vertebra": "L3",
            "template_version": 1,
            "template_source": "高剂量X线/R01.jpg",
        },
    )
    assert selected.status == 200
    undo_select = api.client.post("/api/history/undo", {"subject": "0001"})
    assert undo_select.status == 200
    session = Session(api.subject)
    assert session.template("L3").version == 2
    redo_select = api.client.post("/api/history/redo", {"subject": "0001"})
    assert redo_select.status == 200
    assert Session(api.subject).template("L3").version == 1
    # Restore the fixture's active template for the remaining checks.
    assert api.client.post(
        "/api/history/undo", {"subject": "0001"}
    ).status == 200

    # Branch save/delete undo/redo.
    branch = api.client.post(
        "/api/branches",
        {
            "subject": "0001",
            "series": "低剂量X线序列",
            "action": "flexion",
            "phase": "outbound",
            "start": "f0001",
            "end": "f0002",
        },
    )
    assert branch.status == 200
    branches = api.client.get(
        "/api/branches",
        {"subject": "0001", "series": "低剂量X线序列"},
    ).json()
    assert len(branches["branches"]) == 1
    undo_branch = api.client.post("/api/history/undo", {"subject": "0001"})
    assert undo_branch.status == 200
    branches_after = api.client.get(
        "/api/branches",
        {"subject": "0001", "series": "低剂量X线序列"},
    ).json()
    assert branches_after["branches"] == []
    redo_branch = api.client.post("/api/history/redo", {"subject": "0001"})
    assert redo_branch.status == 200
    branches_redo = api.client.get(
        "/api/branches",
        {"subject": "0001", "series": "低剂量X线序列"},
    ).json()
    assert len(branches_redo["branches"]) == 1

    # Blind repeat deletion across frames can be undone/redone.
    for frame in ("f0001.jpg", "f0002.jpg"):
        assert api.client.post(
            "/api/measurements/save",
            {
                "subject": "0001",
                "series": "低剂量X线序列",
                "frame": frame,
                "vertebra": "L2",
                "transform": {"cx": 60.0, "cy": 60.0, "lam": 0.5, "phi_deg": 0.0},
                "review_state": "draft",
                "repeat": "R2",
            },
        ).status == 200
    deleted = api.client.post(
        "/api/repeats/delete", {"subject": "0001", "repeat": "R2"}
    )
    assert deleted.status == 200
    assert deleted.json()["deleted"] == 2
    repeats_after = api.client.get(
        "/api/repeats",
        {"subject": "0001", "series": "低剂量X线序列", "frame": "f0001.jpg"},
    ).json()
    assert repeats_after["repeat_ids"] == []
    undo_repeat = api.client.post("/api/history/undo", {"subject": "0001"})
    assert undo_repeat.status == 200
    assert undo_repeat.json()["action"] == "删除盲标 R2"
    repeats_restored = api.client.get(
        "/api/repeats",
        {"subject": "0001", "series": "低剂量X线序列", "frame": "f0001.jpg"},
    ).json()
    assert repeats_restored["repeat_ids"] == ["R2"]
    redo_repeat = api.client.post("/api/history/redo", {"subject": "0001"})
    assert redo_repeat.status == 200
    repeats_redone = api.client.get(
        "/api/repeats",
        {"subject": "0001", "series": "低剂量X线序列", "frame": "f0002.jpg"},
    ).json()
    assert repeats_redone["repeat_ids"] == []


def test_history_new_mutation_clears_redo(api):
    base = {"subject": "0001", "series": "低剂量X线序列", "frame": "f0001.jpg"}
    assert api.client.post(
        "/api/measurements/save",
        {
            **base,
            "vertebra": "L2",
            "transform": {"cx": 60.0, "cy": 60.0, "lam": 0.5, "phi_deg": 0.0},
        },
    ).status == 200
    assert api.client.post("/api/history/undo", {"subject": "0001"}).status == 200
    history = api.client.get("/api/history", {"subject": "0001"}).json()
    assert history["can_redo"] is True

    assert api.client.post(
        "/api/measurements/save",
        {
            **base,
            "vertebra": "L3",
            "transform": {"cx": 70.0, "cy": 70.0, "lam": 0.6, "phi_deg": 0.0},
            "template_version": 2,
            "template_source": "高剂量X线/R02.jpg",
        },
    ).status == 200
    history_after = api.client.get("/api/history", {"subject": "0001"}).json()
    assert history_after["can_undo"] is True
    assert history_after["can_redo"] is False
    assert api.client.post("/api/history/redo", {"subject": "0001"}).status == 409


def test_frames_draft_counts_and_repeat_scope(api):
    base = {"subject": "0001", "series": "低剂量X线序列"}
    # Primary f0001: one human draft.
    assert api.client.post(
        "/api/measurements/save",
        {
            **base,
            "frame": "f0001.jpg",
            "vertebra": "L2",
            "transform": {"cx": 60.0, "cy": 60.0, "lam": 0.5, "phi_deg": 0.0},
            "review_state": "draft",
            "source": "web",
        },
    ).status == 200
    # Primary f0002: one AI draft.
    assert api.client.post(
        "/api/measurements/save",
        {
            **base,
            "frame": "f0002.jpg",
            "vertebra": "L3",
            "transform": {"cx": 70.0, "cy": 70.0, "lam": 0.5, "phi_deg": 0.0},
            "review_state": "draft",
            "source": "llm:test",
            "template_version": 2,
            "template_source": "高剂量X线/R02.jpg",
        },
    ).status == 200
    # Blind repeat R2 on f0001 only. It must not leak into primary frames and
    # primary f0002 must not leak into repeat R2.
    assert api.client.post(
        "/api/measurements/save",
        {
            **base,
            "frame": "f0001.jpg",
            "vertebra": "L2",
            "transform": {"cx": 80.0, "cy": 60.0, "lam": 0.5, "phi_deg": 0.0},
            "review_state": "draft",
            "repeat": "R2",
        },
    ).status == 200

    primary = api.client.get("/api/frames", {**base, "limit": 5000}).json()
    assert primary["repeat"] is None
    by_name = {row["name"]: row for row in primary["frames"]}
    assert by_name["f0001.jpg"]["drafts"] == 1
    assert by_name["f0001.jpg"]["ai_drafts"] == 0
    assert by_name["f0002.jpg"]["drafts"] == 1
    assert by_name["f0002.jpg"]["ai_drafts"] == 1
    assert by_name["f0003.jpg"]["drafts"] == 0
    assert by_name["f0003.jpg"]["ai_drafts"] == 0

    repeat = api.client.get(
        "/api/frames", {**base, "limit": 5000, "repeat": "R2"}
    ).json()
    assert repeat["repeat"] == "R2"
    repeat_by_name = {row["name"]: row for row in repeat["frames"]}
    assert repeat_by_name["f0001.jpg"]["drafts"] == 1
    assert repeat_by_name["f0001.jpg"]["ai_drafts"] == 0
    assert repeat_by_name["f0002.jpg"]["status"] == "none"
    assert repeat_by_name["f0002.jpg"]["drafts"] == 0

    missing_repeat = api.client.get(
        "/api/frames", {**base, "limit": 5000, "repeat": "R9"}
    ).json()
    assert all(row["status"] == "none" for row in missing_repeat["frames"])


def test_context_previous_annotations_and_repeat_isolation(api):
    base = {"subject": "0001", "series": "低剂量X线序列"}
    assert api.client.post(
        "/api/measurements/save",
        {
            **base,
            "frame": "f0001.jpg",
            "vertebra": "L2",
            "transform": {"cx": 20.0, "cy": 20.0, "lam": 0.4, "phi_deg": 0.0},
            "review_state": "draft",
        },
    ).status == 200
    assert api.client.post(
        "/api/measurements/save",
        {
            **base,
            "frame": "f0001.jpg",
            "vertebra": "L2",
            "transform": {"cx": 90.0, "cy": 80.0, "lam": 0.7, "phi_deg": 5.0},
            "review_state": "draft",
            "repeat": "R2",
        },
    ).status == 200

    primary = api.client.get("/api/context", {**base, "frame": "f0002.jpg"}).json()
    assert primary["previous_frame"] == "f0001.jpg"
    assert primary["previous_annotations"]["L2"]["transform"]["cx"] == pytest.approx(20.0)

    repeat = api.client.get(
        "/api/context", {**base, "frame": "f0002.jpg", "repeat": "R2"}
    ).json()
    assert repeat["previous_frame"] == "f0001.jpg"
    assert repeat["previous_annotations"]["L2"]["transform"]["cx"] == pytest.approx(90.0)

    empty_repeat = api.client.get(
        "/api/context", {**base, "frame": "f0002.jpg", "repeat": "R9"}
    ).json()
    assert empty_repeat["previous_frame"] == "f0001.jpg"
    assert empty_repeat["previous_annotations"] == {}

    first = api.client.get("/api/context", {**base, "frame": "f0001.jpg"}).json()
    assert first["previous_frame"] is None
    assert first["previous_annotations"] == {}


def test_guidance_suggestion_is_readonly(api):
    root = api.data_root / "0002"
    low = root / "low"
    low.mkdir(parents=True)
    arr = np.zeros((100, 100), dtype=np.uint8)
    arr[30:70, 30:70] = 220
    Image.fromarray(arr, mode="L").save(low / "f0001.jpg")
    session = Session(root)
    template = Template.build(
        "L2",
        [[30, 30], [70, 30], [70, 70], [30, 70]],
        [0, 1],
        "low/f0001.jpg",
        sign=1,
    )
    session.save_template(template)
    frame_file = root / ".anno" / "frames" / "low__f0001.json"

    response = api.client.post(
        "/api/guidance/suggest",
        {
            "subject": "0002",
            "series": "low",
            "frame": "f0001.jpg",
            "vertebra": "L2",
            "transform": {"cx": 54.0, "cy": 54.0, "lam": 1.0, "phi_deg": 0.0},
        },
    )
    assert response.status == 200
    data = response.json()
    assert data["ok"] is True
    assert data["applied"] is False
    assert data["read_only"] is True
    suggestion = data["suggestion"]
    assert suggestion is not None
    assert suggestion["dx"] <= -2
    assert suggestion["dy"] <= -2
    assert suggestion["gain"] > 0
    assert data["suggested_transform"]["cx"] == pytest.approx(54 + suggestion["dx"])
    assert data["suggested_transform"]["cy"] == pytest.approx(54 + suggestion["dy"])
    assert not frame_file.exists()
    assert api.client.get("/api/history", {"subject": "0002"}).json()["can_undo"] is False

    bad = api.client.post(
        "/api/guidance/suggest",
        {
            "subject": "0002",
            "series": "low",
            "frame": "f0001.jpg",
            "vertebra": "L2",
            "transform": {"cx": 54.0, "cy": 54.0},
        },
    )
    assert bad.status == 400


def test_export_summary_counts_and_repeat_isolation(api):
    base = {"subject": "0001", "series": "低剂量X线序列", "frame": "f0001.jpg"}
    assert api.client.post(
        "/api/measurements/save",
        {
            **base,
            "vertebra": "L2",
            "transform": {"cx": 60.0, "cy": 60.0, "lam": 0.5, "phi_deg": 0.0},
            "review_state": "confirmed",
            "source": "web",
        },
    ).status == 200
    assert api.client.post(
        "/api/measurements/save",
        {
            **base,
            "vertebra": "L3",
            "transform": {"cx": 70.0, "cy": 70.0, "lam": 0.5, "phi_deg": 0.0},
            "review_state": "draft",
            "source": "llm:test",
            "template_version": 2,
            "template_source": "高剂量X线/R02.jpg",
        },
    ).status == 200
    assert api.client.post(
        "/api/missing",
        {
            **base,
            "vertebra": "L5",
            "reason": "occluded",
            "review_state": "draft",
            "source": "llm:test",
        },
    ).status == 200
    # Repeat files must not be counted by export summary.
    assert api.client.post(
        "/api/measurements/save",
        {
            **base,
            "vertebra": "L2",
            "transform": {"cx": 90.0, "cy": 90.0, "lam": 0.5, "phi_deg": 0.0},
            "review_state": "draft",
            "source": "llm:test",
            "repeat": "R2",
        },
    ).status == 200

    summary = api.client.get("/api/export/summary", {"subject": "0001"})
    assert summary.status == 200
    data = summary.json()
    assert data["subject"] == "0001"
    assert data["frames"]["total"] == 5
    assert data["frames"]["draft"] == 1
    assert data["frames"]["none"] == 4
    assert data["frames"]["with_drafts"] == 1
    assert data["frames"]["with_ai_drafts"] == 1
    assert data["measurements"]["confirmed"] == 1
    assert data["measurements"]["draft"] == 1
    assert data["measurements"]["ai_drafts"] == 1
    assert data["missing"]["draft"] == 1
    assert data["missing"]["ai_drafts"] == 1
    assert data["drafts_total"] == 2
    assert data["ai_drafts_total"] == 2


def test_batch_apply_all_templates_and_single_history_entry(api):
    base = {"subject": "0001", "series": "低剂量X线序列"}
    assert api.client.post(
        "/api/measurements/save",
        {
            **base,
            "frame": "f0001.jpg",
            "vertebra": "L2",
            "transform": {"cx": 60.0, "cy": 60.0, "lam": 0.5, "phi_deg": 0.0},
            "review_state": "draft",
        },
    ).status == 200
    result = api.client.post(
        "/api/measurements/batch_apply",
        {
            **base,
            "frame": "f0001.jpg",
            "vertebra": "L2",
            "count": 2,
            "all_templates": True,
        },
    )
    assert result.status == 200
    data = result.json()
    assert data["all_templates"] is True
    assert data["vertebrae"] == ["L2", "L3"]
    assert data["created"] == 4
    assert set(data["by_vertebra"]) == {"L2", "L3"}
    for frame in ("f0002.jpg", "f0003.jpg"):
        ctx = api.client.get("/api/context", {**base, "frame": frame}).json()
        assert set(ctx["frame_detail"]["vertebrae"]) == {"L2", "L3"}
        assert all(
            item["review_state"] == "draft"
            for item in ctx["frame_detail"]["vertebrae"].values()
        )

    undo = api.client.post("/api/history/undo", {"subject": "0001"})
    assert undo.status == 200
    assert undo.json()["action"] == "批量应用全部模板"
    for frame in ("f0002.jpg", "f0003.jpg"):
        ctx = api.client.get("/api/context", {**base, "frame": frame}).json()
        assert ctx["frame_detail"]["vertebrae"] == {}


def test_data_root_switch_persists_and_updates_workspace(api, monkeypatch):
    config_dir = api.tmp_path / "config"
    monkeypatch.setenv("LUMBARLABEL_CONFIG_DIR", str(config_dir))
    new_root = api.tmp_path / "new-data"

    response = api.client.post(
        "/api/settings/data_root", {"data_root": str(new_root)}
    )
    assert response.status == 200
    payload = response.json()
    assert payload["ok"] is True
    assert Path(payload["data_root"]) == new_root.resolve()
    assert new_root.is_dir()

    health = api.client.get("/api/health").json()
    assert health["data_root"] == str(new_root.resolve())
    settings = json.loads(
        (config_dir / "settings.json").read_text(encoding="utf-8")
    )
    assert settings["data_root"] == str(new_root.resolve())

    empty = api.client.get("/api/subjects").json()
    assert empty["subjects"] == []
    assert empty["data_root"] == str(new_root.resolve())

    _make_image(new_root / "0009" / "sequence" / "first.jpg")
    listed = api.client.get("/api/subjects").json()
    assert [row["name"] for row in listed["subjects"]] == ["0009"]

    invalid = api.client.post("/api/settings/data_root", {"data_root": ""})
    assert invalid.status == 400


def test_repeat_delete_cleans_sidecars_restores_on_undo_and_keeps_prefix_peers(api):
    base = {"subject": "0001", "series": "低剂量X线序列"}
    low_image_1 = api.low / "f0001.jpg"
    low_image_2 = api.low / "f0002.jpg"
    for frame in ("f0001.jpg", "f0002.jpg"):
        for _ in range(2):
            res = api.client.post(
                "/api/measurements/save",
                {
                    **base,
                    "frame": frame,
                    "vertebra": "L2",
                    "transform": {
                        "cx": 70.0,
                        "cy": 50.0,
                        "lam": 0.8,
                        "phi_deg": 0.0,
                    },
                    "review_state": "draft",
                    "repeat": "R2",
                },
            )
            assert res.status == 200
    for _ in range(2):
        assert api.client.post(
            "/api/measurements/save",
            {
                **base,
                "frame": "f0001.jpg",
                "vertebra": "L2",
                "transform": {
                    "cx": 75.0,
                    "cy": 55.0,
                    "lam": 0.8,
                    "phi_deg": 0.0,
                },
                "review_state": "draft",
                "repeat": "R2_A",
            },
        ).status == 200

    store = Session(api.subject).store
    target_1 = store.repeat_path(low_image_1, "R2")
    target_2 = store.repeat_path(low_image_2, "R2")
    peer = store.repeat_path(low_image_1, "R2_A")
    for path in (target_1, target_2, peer):
        assert path.exists()
        assert path.with_name(path.name + ".bak").exists()
        assert path.with_name(path.name + ".lock").exists()

    deleted = api.client.post(
        "/api/repeats/delete", {"subject": "0001", "repeat": "R2"}
    )
    assert deleted.status == 200, deleted.body
    assert deleted.json()["deleted"] == 2
    for path in (target_1, target_2):
        assert not path.exists()
        assert not path.with_name(path.name + ".bak").exists()
        assert not path.with_name(path.name + ".lock").exists()
    assert peer.exists()
    assert peer.with_name(peer.name + ".bak").exists()
    assert peer.with_name(peer.name + ".lock").exists()
    assert store.list_repeats(low_image_1) == ["R2_A"]

    undo = api.client.post("/api/history/undo", {"subject": "0001"})
    assert undo.status == 200, undo.body
    assert undo.json()["action"] == "删除盲标 R2"
    assert target_1.exists() and target_2.exists()
    restored = store.load_repeat(low_image_1, "R2", 160, 120)
    assert set(restored.vertebrae) == {"L2"}
    assert restored.vertebrae["L2"].centroid[0] == pytest.approx(70.0)
    listed = api.client.get(
        "/api/repeats",
        {**base, "frame": "f0001.jpg"},
    ).json()
    assert set(listed["repeat_ids"]) == {"R2", "R2_A"}


def test_history_log_entries_include_series_and_frame_context(api):
    low = "低剂量X线序列"
    high = "高剂量X线"
    low_base = {"subject": "0001", "series": low}

    def latest_entry():
        log = api.client.get("/api/history/log", {"subject": "0001"}).json()
        assert log["position"] >= 1
        return log["entries"][log["position"] - 1]

    assert api.client.post(
        "/api/measurements/save",
        {
            **low_base,
            "frame": "f0001.jpg",
            "vertebra": "L2",
            "transform": {
                "cx": 70.0,
                "cy": 50.0,
                "lam": 0.8,
                "phi_deg": 0.0,
            },
            "review_state": "draft",
        },
    ).status == 200
    entry = latest_entry()
    assert (entry["label"], entry["series"], entry["frame"]) == (
        "保存 L2",
        low,
        "f0001.jpg",
    )

    assert api.client.post(
        "/api/measurements/confirm",
        {**low_base, "frame": "f0001.jpg"},
    ).status == 200
    entry = latest_entry()
    assert (entry["label"], entry["series"], entry["frame"]) == (
        "确认标注",
        low,
        "f0001.jpg",
    )

    assert api.client.post(
        "/api/measurements/delete",
        {
            **low_base,
            "frame": "f0001.jpg",
            "vertebra": "L2",
            "overwrite_confirmed": True,
        },
    ).status == 200
    entry = latest_entry()
    assert (entry["label"], entry["series"], entry["frame"]) == (
        "删除 L2",
        low,
        "f0001.jpg",
    )

    selected = api.client.post(
        "/api/templates/select",
        {
            "subject": "0001",
            "vertebra": "L3",
            "template_source": "高剂量X线/R01.jpg",
            "template_version": 1,
            "series": high,
            "frame": "R01.jpg",
        },
    )
    assert selected.status == 200, selected.body
    entry = latest_entry()
    assert (entry["label"], entry["series"], entry["frame"]) == (
        "切换 L3 模板",
        high,
        "R01.jpg",
    )

    assert api.client.post(
        "/api/missing",
        {
            **low_base,
            "frame": "f0001.jpg",
            "vertebra": "L2",
            "reason": "occluded",
        },
    ).status == 200
    entry = latest_entry()
    assert (entry["label"], entry["series"], entry["frame"]) == (
        "标记 L2 缺失",
        low,
        "f0001.jpg",
    )

    assert api.client.post(
        "/api/measurements/save",
        {
            **low_base,
            "frame": "f0001.jpg",
            "vertebra": "L2",
            "transform": {
                "cx": 60.0,
                "cy": 45.0,
                "lam": 0.8,
                "phi_deg": 0.0,
            },
            "review_state": "draft",
            "overwrite_confirmed": True,
        },
    ).status == 200
    assert api.client.post(
        "/api/missing",
        {
            **low_base,
            "frame": "f0001.jpg",
            "vertebra": "L2",
            "position": "measured",
            "direction": "missing",
            "reason": "occluded",
        },
    ).status == 200
    entry = latest_entry()
    assert (entry["label"], entry["series"], entry["frame"]) == (
        "设置 L2 可见性",
        low,
        "f0001.jpg",
    )
    assert api.client.post(
        "/api/missing/clear",
        {**low_base, "frame": "f0001.jpg", "vertebra": "L2"},
    ).status == 200
    entry = latest_entry()
    assert (entry["label"], entry["series"], entry["frame"]) == (
        "清除 L2 缺失",
        low,
        "f0001.jpg",
    )

    batch = api.client.post(
        "/api/measurements/batch_apply",
        {**low_base, "frame": "f0001.jpg", "vertebra": "L2", "count": 1},
    )
    assert batch.status == 200, batch.body
    entry = latest_entry()
    assert (entry["label"], entry["series"], entry["frame"]) == (
        "批量应用 L2",
        low,
        "f0001.jpg",
    )

    carried = api.client.post(
        "/api/measurements/carry",
        {**low_base, "frame": "f0003.jpg"},
    )
    assert carried.status == 200, carried.body
    entry = latest_entry()
    assert (entry["label"], entry["series"], entry["frame"]) == (
        "沿用上一帧",
        low,
        "f0003.jpg",
    )

    branch = api.client.post(
        "/api/branches",
        {
            **low_base,
            "action": "flexion",
            "phase": "outbound",
            "start": "f0001",
            "end": "f0002",
        },
    )
    assert branch.status == 200, branch.body
    entry = latest_entry()
    assert (entry["label"], entry["series"], entry["frame"]) == (
        "新建动作分支",
        low,
        None,
    )
