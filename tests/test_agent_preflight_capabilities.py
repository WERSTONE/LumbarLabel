"""Tests for agent track preflight and capability-check endpoints.

All data is created inside pytest temporary directories; real subject data is
never read or written.
"""
from __future__ import annotations

import http.client
import json
from pathlib import Path
import socket
import threading
from urllib.parse import urlencode

import numpy as np
from PIL import Image
import pytest

from lumbarlabel.api import ApiState, create_server
from lumbarlabel.core.models import MissingRecord, Template, VERTEBRAE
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

    def post(self, path: str, payload: dict) -> Response:
        return self.request("POST", path, json_body=payload)


def _make_image(path: Path) -> None:
    path.parent.mkdir(parents=True, exist_ok=True)
    yy, xx = np.mgrid[0:120, 0:160]
    array = (110 + 40 * np.sin(xx / 7.0) * np.cos(yy / 5.0)).astype(np.uint8)
    Image.fromarray(array, mode="L").save(path)


def _template(root: Path, vertebra: str, source: str) -> Template:
    session = Session(root)
    template = Template.build(
        vertebra,
        [[20, 20], [70, 20], [70, 80], [20, 80]],
        [0, 1],
        source,
        sign=1,
    )
    session.save_template(template)
    return template


def _confirmed_measurement(template: Template, vertebra: str, *, cx: float = 70, cy: float = 50):
    from lumbarlabel.core.models import Measurement, Transform

    measurement = Measurement.from_template(
        template, Transform(cx=cx, cy=cy, lam=0.8, phi_deg=0)
    )
    measurement.vertebra = vertebra
    measurement.review_state = "confirmed"
    measurement.source = "human"
    return measurement


def _snapshot_tree(root: Path) -> dict[str, bytes]:
    return {
        path.relative_to(root).as_posix(): path.read_bytes()
        for path in sorted(root.rglob("*"))
        if path.is_file()
    }


@pytest.fixture()
def api(tmp_path: Path, monkeypatch: pytest.MonkeyPatch):
    monkeypatch.setenv("LUMBARLABEL_CONFIG_DIR", str(tmp_path / "config"))
    monkeypatch.delenv("LUMBARLABEL_AGENT_API_KEY", raising=False)
    monkeypatch.delenv("LUMBARLABEL_AGENT_ENABLED", raising=False)
    monkeypatch.delenv("LUMBARLABEL_AGENT_BASE_URL", raising=False)
    monkeypatch.delenv("LUMBARLABEL_AGENT_MODEL", raising=False)
    data_root = tmp_path / "data"
    data_root.mkdir()
    state = ApiState(data_root=data_root)
    server = create_server(state, host="127.0.0.1", port=0)
    host, port = server.server_address[:2]
    thread = threading.Thread(target=server.serve_forever, daemon=True)
    thread.start()
    client = Client(host, port)
    try:
        yield {
            "client": client,
            "state": state,
            "data_root": data_root,
            "tmp_path": tmp_path,
        }
    finally:
        server.shutdown()
        server.server_close()
        thread.join(timeout=5)
        state.agent_manager.shutdown()


def _build_preflight_dataset(data_root: Path) -> Path:
    subject = data_root / "0001"
    series = subject / "高剂量X线"
    for index in range(1, 7):
        _make_image(series / f"R{index:02d}.jpg")
    l1 = _template(subject, "L1", "高剂量X线/R01.jpg")
    _template(subject, "L2", "高剂量X线/R01.jpg")

    # Anchor frame: confirmed L1 only.
    anchor = Session(subject)
    anchor.open_image(series / "R01.jpg", 160, 120)
    anchor.add_measurement(_confirmed_measurement(l1, "L1"))

    # R02: every vertebra is recorded -> skipped as already_recorded.
    full = Session(subject)
    full.open_image(series / "R02.jpg", 160, 120)
    full.add_measurement(_confirmed_measurement(l1, "L1"))
    for level in VERTEBRAE[1:]:
        full.mark_missing(
            MissingRecord(
                vertebra=level,
                reason="occluded",
                review_state="confirmed",
                source="human",
            )
        )

    # R03 intentionally has no records -> L1/L2 are pending via templates.

    # R04: template levels L1/L2 are recorded, other levels are unrecorded and
    # untemplated -> pending is empty while unrecorded is non-empty.
    no_template = Session(subject)
    no_template.open_image(series / "R04.jpg", 160, 120)
    no_template.add_measurement(_confirmed_measurement(l1, "L1"))
    no_template.add_measurement(_confirmed_measurement(l1, "L2"))

    # R05/R06 intentionally have no records.

    # Second subject with frames but no templates at all.
    subject2 = data_root / "0002"
    series2 = subject2 / "高剂量X线"
    _make_image(series2 / "R01.jpg")
    _make_image(series2 / "R02.jpg")
    return subject


def test_track_preflight_reports_pending_skip_reasons_and_truncation(api):
    client: Client = api["client"]
    data_root: Path = api["data_root"]
    _build_preflight_dataset(data_root)
    before = _snapshot_tree(data_root)

    base_query = {"subject": "0001", "series": "高剂量X线", "frame": "R01.jpg"}

    # Default frame_count is 3 (R02, R03, R04).
    default_res = client.get("/api/agent/track_preflight", base_query)
    assert default_res.status == 200, default_res.body
    default_payload = default_res.json()
    assert default_payload == {
        "subject": "0001",
        "series": "高剂量X线",
        "frame": "R01.jpg",
        "requested_frame_count": 3,
        "frame_count": 3,
        "total_pending": 2,
        "skipped_frames": 2,
        "frames": [
            {
                "frame": "R02.jpg",
                "pending": [],
                "skipped": True,
                "reason": "already_recorded",
            },
            {
                "frame": "R03.jpg",
                "pending": ["L1", "L2"],
                "skipped": False,
                "reason": "",
            },
            {
                "frame": "R04.jpg",
                "pending": [],
                "skipped": True,
                "reason": "no_template",
            },
        ],
    }

    # Explicit frame_count beyond remaining frames is limited by series end.
    explicit_res = client.get(
        "/api/agent/track_preflight", {**base_query, "frame_count": "6"}
    )
    assert explicit_res.status == 200, explicit_res.body
    explicit_payload = explicit_res.json()
    assert explicit_payload["requested_frame_count"] == 6
    assert explicit_payload["frame_count"] == 5
    assert [item["frame"] for item in explicit_payload["frames"]] == [
        "R02.jpg",
        "R03.jpg",
        "R04.jpg",
        "R05.jpg",
        "R06.jpg",
    ]
    assert explicit_payload["total_pending"] == 6
    assert explicit_payload["skipped_frames"] == 2
    assert explicit_payload["frames"][3] == {
        "frame": "R05.jpg",
        "pending": ["L1", "L2"],
        "skipped": False,
        "reason": "",
    }
    assert explicit_payload["frames"][4] == {
        "frame": "R06.jpg",
        "pending": ["L1", "L2"],
        "skipped": False,
        "reason": "",
    }

    # Truncation near the end of the series.
    near_end = client.get(
        "/api/agent/track_preflight",
        {"subject": "0001", "series": "高剂量X线", "frame": "R04.jpg", "frame_count": "5"},
    )
    assert near_end.status == 200, near_end.body
    near_payload = near_end.json()
    assert near_payload["requested_frame_count"] == 5
    assert near_payload["frame_count"] == 2
    assert near_payload["total_pending"] == 4
    assert near_payload["skipped_frames"] == 0
    assert [item["frame"] for item in near_payload["frames"]] == ["R05.jpg", "R06.jpg"]

    # Last frame has no subsequent frames: 200 with empty frames.
    no_next = client.get(
        "/api/agent/track_preflight",
        {"subject": "0001", "series": "高剂量X线", "frame": "R06.jpg"},
    )
    assert no_next.status == 200, no_next.body
    assert no_next.json() == {
        "subject": "0001",
        "series": "高剂量X线",
        "frame": "R06.jpg",
        "requested_frame_count": 3,
        "frame_count": 0,
        "total_pending": 0,
        "skipped_frames": 0,
        "frames": [],
    }

    # Subject with no templates: unrecorded levels exist but pending is empty.
    no_tpl = client.get(
        "/api/agent/track_preflight",
        {"subject": "0002", "series": "高剂量X线", "frame": "R01.jpg"},
    )
    assert no_tpl.status == 200, no_tpl.body
    no_tpl_payload = no_tpl.json()
    assert no_tpl_payload["frame_count"] == 1
    assert no_tpl_payload["total_pending"] == 0
    assert no_tpl_payload["skipped_frames"] == 1
    assert no_tpl_payload["frames"] == [
        {
            "frame": "R02.jpg",
            "pending": [],
            "skipped": True,
            "reason": "no_template",
        }
    ]

    # Preflight is read-only: no annotation files created or changed.
    after = _snapshot_tree(data_root)
    assert after == before


@pytest.mark.parametrize("value", ["abc", "0", "-1"])
def test_track_preflight_rejects_invalid_frame_count(api, value):
    client: Client = api["client"]
    _build_preflight_dataset(api["data_root"])
    base_query = {"subject": "0001", "series": "高剂量X线", "frame": "R01.jpg"}
    res = client.get(
        "/api/agent/track_preflight", {**base_query, "frame_count": value}
    )
    assert res.status == 400, f"frame_count={value!r} returned {res.status}: {res.body!r}"


def _chat_completion(message: dict) -> dict:
    return {
        "choices": [{"message": message}],
        "usage": {"prompt_tokens": 11, "completion_tokens": 7, "total_tokens": 18},
    }


def _tool_call_message(color: str) -> dict:
    return {
        "role": "assistant",
        "content": None,
        "tool_calls": [
            {
                "id": "call_color_1",
                "type": "function",
                "function": {
                    "name": "report_shape_color",
                    "arguments": json.dumps({"color": color}),
                },
            }
        ],
    }


def test_capability_endpoint_detects_vision_tool_calling_and_errors(api):
    from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

    replies = [
        _chat_completion(_tool_call_message("red")),
        _chat_completion(_tool_call_message("blue")),
        _chat_completion({"role": "assistant", "content": "I cannot inspect images."}),
    ]
    calls: list[dict] = []

    class Handler(BaseHTTPRequestHandler):
        protocol_version = "HTTP/1.1"

        def log_message(self, fmt, *args):
            pass

        def _json(self, status: int, payload: dict) -> None:
            data = json.dumps(payload, ensure_ascii=False).encode("utf-8")
            self.send_response(status)
            self.send_header("Content-Type", "application/json; charset=utf-8")
            self.send_header("Content-Length", str(len(data)))
            self.end_headers()
            self.wfile.write(data)

        def do_POST(self):  # noqa: N802
            length = int(self.headers.get("Content-Length", "0"))
            body = json.loads(self.rfile.read(length).decode("utf-8"))
            calls.append(
                {
                    "path": self.path,
                    "auth": self.headers.get("Authorization"),
                    "body": body,
                }
            )
            if self.path != "/v1/chat/completions":
                self._json(404, {"error": {"message": "not found"}})
                return
            reply = replies.pop(0) if replies else _chat_completion(
                {"role": "assistant", "content": "done"}
            )
            self._json(200, reply)

    server = ThreadingHTTPServer(("127.0.0.1", 0), Handler)
    thread = threading.Thread(target=server.serve_forever, daemon=True)
    thread.start()
    host, port = server.server_address[:2]
    base_url = f"http://{host}:{port}/v1"
    secret = "capability-secret-key"
    client: Client = api["client"]
    try:
        overrides = {
            "base_url": base_url,
            "model": "mock-vision",
            "api_key": secret,
        }

        # Red tool call -> vision + tool calling OK.
        res_red = client.post("/api/agent/test_capabilities", overrides)
        assert res_red.status == 200, res_red.body
        payload_red = res_red.json()
        assert payload_red["ok"] is True
        assert payload_red["tool_calling"] is True
        assert payload_red["vision"] is True
        assert payload_red["detected_color"] == "red"
        assert secret not in json.dumps(payload_red, ensure_ascii=False)

        assert len(calls) == 1
        first_call = calls[0]
        assert first_call["path"] == "/v1/chat/completions"
        assert first_call["auth"] == f"Bearer {secret}"
        body = first_call["body"]
        assert body["model"] == "mock-vision"
        messages = body.get("messages", [])
        image_urls = []
        for message in messages:
            content = message.get("content")
            if isinstance(content, list):
                for part in content:
                    if isinstance(part, dict) and part.get("type") == "image_url":
                        image = part.get("image_url")
                        if isinstance(image, dict):
                            image_urls.append(image.get("url"))
        assert any(
            isinstance(url, str) and url.startswith("data:image/png;base64,")
            for url in image_urls
        ), messages
        tool_names = [
            (tool.get("function") or {}).get("name")
            for tool in body.get("tools", [])
            if isinstance(tool, dict)
        ]
        assert "report_shape_color" in tool_names

        # Wrong color -> tool called but vision failed.
        res_blue = client.post("/api/agent/test_capabilities", overrides)
        assert res_blue.status == 200, res_blue.body
        payload_blue = res_blue.json()
        assert payload_blue["ok"] is False
        assert payload_blue["tool_calling"] is True
        assert payload_blue["vision"] is False
        assert payload_blue["detected_color"] == "blue"
        assert secret not in json.dumps(payload_blue, ensure_ascii=False)

        # Plain assistant text with no tool call.
        res_text = client.post("/api/agent/test_capabilities", overrides)
        assert res_text.status == 200, res_text.body
        payload_text = res_text.json()
        assert payload_text["ok"] is False
        assert payload_text["tool_calling"] is False
        assert payload_text["vision"] is False
        assert payload_text.get("detected_color") is None
        assert secret not in json.dumps(payload_text, ensure_ascii=False)

        # Bad endpoint path -> provider error, response still 200 and ok false.
        res_bad = client.post(
            "/api/agent/test_capabilities",
            {
                "base_url": f"http://{host}:{port}/bad",
                "model": "mock-vision",
                "api_key": secret,
            },
        )
        assert res_bad.status == 200, res_bad.body
        payload_bad = res_bad.json()
        assert payload_bad["ok"] is False
        assert payload_bad["tool_calling"] is False
        assert payload_bad["vision"] is False
        assert isinstance(payload_bad.get("error"), str) and payload_bad["error"]
        assert secret not in json.dumps(payload_bad, ensure_ascii=False)

        # Unreachable endpoint -> provider error, ok false.
        with socket.socket() as sock:
            sock.bind(("127.0.0.1", 0))
            unused_port = sock.getsockname()[1]
        res_unreachable = client.post(
            "/api/agent/test_capabilities",
            {
                "base_url": f"http://127.0.0.1:{unused_port}/v1",
                "model": "mock-vision",
                "api_key": secret,
            },
        )
        assert res_unreachable.status == 200, res_unreachable.body
        payload_unreachable = res_unreachable.json()
        assert payload_unreachable["ok"] is False
        assert payload_unreachable["tool_calling"] is False
        assert payload_unreachable["vision"] is False
        assert (
            isinstance(payload_unreachable.get("error"), str)
            and payload_unreachable["error"]
        )
        assert secret not in json.dumps(payload_unreachable, ensure_ascii=False)

        # Overrides are not persisted by the capability test.
        cfg = client.get("/api/agent/config").json()
        assert secret not in json.dumps(cfg, ensure_ascii=False)
    finally:
        server.shutdown()
        server.server_close()
        thread.join(timeout=5)
