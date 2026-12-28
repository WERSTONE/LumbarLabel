"""HTTP API sidecar tests using a real local server on an ephemeral port."""
from __future__ import annotations

import http.client
import io
import json
from pathlib import Path
import threading
from types import SimpleNamespace
from urllib.parse import urlencode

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
        {"name": "f0001.jpg", "stem": "f0001", "status": "none"},
        {"name": "f0002.jpg", "stem": "f0002", "status": "none"},
        {"name": "f0003.jpg", "stem": "f0003", "status": "none"},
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
    conflict = api.client.post("/api/measurements/save", save_payload)
    assert conflict.status == 409
    conflict_data = conflict.json()
    assert set(conflict_data) >= {"error", "detail"}
    assert "confirmed" in conflict_data["error"]
    assert conflict.headers.get("access-control-allow-origin") == "*"

    # Saving with review_state=confirmed is an allowed human confirm.
    reopened = api.client.post(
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

    deleted_missing = api.client.post(
        "/api/measurements/delete",
        {**base, "vertebra": "L4"},
    )
    assert deleted_missing.status == 200
    assert "L4" not in deleted_missing.json()["frame"]["missing"]
    assert deleted_missing.json()["frame_status"] == "partial"

    deleted = api.client.post(
        "/api/measurements/delete",
        {**base, "vertebra": "L2"},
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

    options = api.client.request("OPTIONS", "/api/health")
    assert options.status in (200, 204)
    assert options.headers.get("access-control-allow-origin") == "*"
    allow_methods = options.headers.get("access-control-allow-methods", "")
    assert {"GET", "POST", "OPTIONS"} <= {
        item.strip() for item in allow_methods.split(",")
    }
    assert "content-type" in options.headers.get(
        "access-control-allow-headers", ""
    ).lower()

    health = api.client.get("/api/health")
    assert health.headers.get("access-control-allow-origin") == "*"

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
