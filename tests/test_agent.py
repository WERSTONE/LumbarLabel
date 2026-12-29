"""Tests for the built-in task agent runtime and HTTP endpoints."""
from __future__ import annotations

import http.client
import json
from pathlib import Path
import threading
import time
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
        conn = http.client.HTTPConnection(self.host, self.port, timeout=10)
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


class FakeProvider:
    def __init__(self, turns: list[dict], *, gate: threading.Event | None = None) -> None:
        self.turns = list(turns)
        self.calls: list[list[dict]] = []
        self.tool_names: list[list[str]] = []
        self.gate = gate

    def chat(self, messages, tools, *, timeout=90):
        if self.gate is not None:
            self.gate.wait(timeout=3)
        self.calls.append(json.loads(json.dumps(messages, ensure_ascii=False)))
        self.tool_names.append(
            [item.get("function", {}).get("name", "") for item in tools]
        )
        turn = self.turns.pop(0) if self.turns else {
            "role": "assistant",
            "content": "已完成",
        }
        usage = {"prompt_tokens": 10, "completion_tokens": 5, "total_tokens": 15}
        return turn, usage


def _tool_call(call_id: str, name: str, args: dict) -> dict:
    return {
        "role": "assistant",
        "content": None,
        "tool_calls": [
            {
                "id": call_id,
                "type": "function",
                "function": {"name": name, "arguments": json.dumps(args)},
            }
        ],
    }


def _final(text: str) -> dict:
    return {"role": "assistant", "content": text}


@pytest.fixture()
def agent_api(tmp_path: Path, monkeypatch: pytest.MonkeyPatch):
    monkeypatch.setenv("LUMBARLABEL_CONFIG_DIR", str(tmp_path / "config"))
    monkeypatch.delenv("LUMBARLABEL_AGENT_API_KEY", raising=False)
    monkeypatch.delenv("LUMBARLABEL_AGENT_ENABLED", raising=False)
    data_root = tmp_path / "data"
    subject = data_root / "0001"
    series = subject / "高剂量X线"
    _make_image(series / "R01.jpg")
    _make_image(series / "R02.jpg")
    _make_image(series / "R03.jpg")
    _template(subject, "L1", "高剂量X线/R01.jpg")
    _template(subject, "L2", "高剂量X线/R01.jpg")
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
            "subject": subject,
            "series": series,
            "tmp_path": tmp_path,
        }
    finally:
        server.shutdown()
        server.server_close()
        thread.join(timeout=5)
        state.agent_manager.shutdown()


def _configure(client: Client) -> None:
    res = client.post(
        "/api/agent/config",
        {
            "enabled": True,
            "base_url": "http://127.0.0.1:9/v1",
            "model": "fake-vision",
            "api_key": "test-secret-key",
            "max_steps": 6,
        },
    )
    assert res.status == 200, res.body


def _start(client: Client, task: str, **extra) -> dict:
    payload = {
        "subject": "0001",
        "series": "高剂量X线",
        "frame": "R01.jpg",
        "task": task,
    }
    payload.update(extra)
    res = client.post("/api/agent/jobs", payload)
    assert res.status == 200, res.body
    return res.json()


def _wait_job(client: Client, job_id: str, timeout: float = 6.0) -> dict:
    deadline = time.time() + timeout
    while time.time() < deadline:
        res = client.get(f"/api/agent/jobs/{job_id}")
        assert res.status == 200, res.body
        job = res.json()
        if job["status"] not in {"queued", "running"}:
            return job
        time.sleep(0.03)
    raise AssertionError(f"job did not finish: {job}")


def _context(client: Client, frame: str = "R01.jpg", repeat: str | None = None) -> dict:
    query = {"subject": "0001", "series": "高剂量X线", "frame": frame}
    if repeat:
        query["repeat"] = repeat
    res = client.get("/api/context", query)
    assert res.status == 200, res.body
    return res.json()


def test_agent_config_never_leaks_key_and_validates(agent_api):
    client = agent_api["client"]
    cfg = client.get("/api/agent/config").json()
    assert cfg["enabled"] is False
    assert cfg["configured"] is False
    assert "api_key" not in cfg

    bad = client.post("/api/agent/config", {"base_url": "ftp://example.com"})
    assert bad.status == 400
    unconfigured = client.post(
        "/api/agent/jobs",
        {
            "subject": "0001",
            "series": "高剂量X线",
            "frame": "R01.jpg",
            "task": "review",
        },
    )
    assert unconfigured.status == 400

    _configure(client)
    cfg = client.get("/api/agent/config").json()
    assert cfg["enabled"] is True
    assert cfg["configured"] is True
    assert cfg["has_api_key"] is True
    assert cfg["key_source"] == "file"
    assert "api_key" not in cfg
    assert "test-secret-key" not in json.dumps(cfg)


def test_annotate_job_writes_draft_preview_and_grouped_history(agent_api):
    client = agent_api["client"]
    _configure(client)
    provider = FakeProvider(
        [
            _tool_call(
                "c1",
                "render_vertebra",
                {
                    "vertebra": "L1",
                    "candidate": {
                        "vertebra": "L1",
                        "cx": 70,
                        "cy": 50,
                        "lam": 0.8,
                        "phi_deg": 0,
                    },
                },
            ),
            _tool_call(
                "c2",
                "save_draft",
                {
                    "vertebra": "L1",
                    "cx": 70,
                    "cy": 50,
                    "lam": 0.8,
                    "phi_deg": 0,
                    "template_version": 1,
                },
            ),
            _final("已保存 L1 草稿"),
        ]
    )
    agent_api["state"].agent_manager.provider_factory = lambda cfg: provider
    job = _start(client, "annotate_vertebra", vertebra="L1")
    done = _wait_job(client, job["id"])
    assert done["status"] == "completed", done
    assert done["result"]["message"] == "已保存 L1 草稿"
    assert len(done["result"]["drafts"]) == 1
    assert done["result"]["drafts"][0]["vertebra"] == "L1"
    assert done["result"]["drafts"][0]["review_state"] == "draft"
    assert done["result"]["history_recorded"] is True
    assert done["result"]["history_label"] == "Agent：L1 草稿"
    assert done["has_preview"] is True
    names = [event["name"] for event in done["events"]]
    assert names == ["render_vertebra", "save_draft"]
    # The rendered image was attached as an image_url part in the next turn.
    second_turn = provider.calls[1]
    assert any(
        isinstance(message.get("content"), list)
        and any(part.get("type") == "image_url" for part in message["content"])
        for message in second_turn
    )
    preview = client.get(f"/api/agent/jobs/{job['id']}/preview")
    assert preview.status == 200
    assert preview.content_type == "image/png"
    assert preview.body.startswith(b"\x89PNG")

    ctx = _context(client)
    measurement = ctx["frame_detail"]["vertebrae"]["L1"]
    assert measurement["review_state"] == "draft"
    assert measurement["source"] == "llm"

    history = client.get("/api/history", {"subject": "0001"}).json()
    assert history["can_undo"] is True
    assert history["undo_label"] == "Agent：L1 草稿"
    undone = client.post("/api/history/undo", {"subject": "0001"})
    assert undone.status == 200
    assert "L1" not in _context(client)["frame_detail"]["vertebrae"]
    redone = client.post("/api/history/redo", {"subject": "0001"})
    assert redone.status == 200
    assert _context(client)["frame_detail"]["vertebrae"]["L1"]["source"] == "llm"


def test_review_job_is_read_only(agent_api):
    client = agent_api["client"]
    _configure(client)
    provider = FakeProvider(
        [
            _tool_call("c1", "get_frame_context", {}),
            _tool_call(
                "c2",
                "save_draft",
                {"vertebra": "L1", "cx": 70, "cy": 50, "lam": 0.8, "phi_deg": 0},
            ),
            _final("未发现明显异常。"),
        ]
    )
    agent_api["state"].agent_manager.provider_factory = lambda cfg: provider
    job = _start(client, "review")
    done = _wait_job(client, job["id"])
    assert done["status"] == "completed"
    assert done["result"]["message"] == "未发现明显异常。"
    assert done["result"]["drafts"] == []
    assert done["result"]["history_recorded"] is False
    assert all("save_draft" not in names for names in provider.tool_names)
    assert _context(client)["frame_detail"]["vertebrae"] == {}
    error_events = [event for event in done["events"] if event["status"] == "error"]
    assert error_events and "not available" in error_events[0]["detail"]


def test_confirmed_record_is_never_overwritten(agent_api):
    client = agent_api["client"]
    _configure(client)
    subject = agent_api["subject"]
    session = Session(subject)
    session.open_image(agent_api["series"] / "R01.jpg", 160, 120)
    template = session.template("L1")
    assert template is not None
    from lumbarlabel.core.models import Measurement, Transform

    confirmed = Measurement.from_template(
        template, Transform(cx=68, cy=48, lam=0.9, phi_deg=1.0)
    )
    confirmed.review_state = "confirmed"
    confirmed.source = "human"
    session.add_measurement(confirmed)
    original = confirmed.to_dict()

    provider = FakeProvider(
        [
            _tool_call(
                "c1",
                "save_draft",
                {
                    "vertebra": "L1",
                    "cx": 71,
                    "cy": 52,
                    "lam": 0.8,
                    "phi_deg": 0,
                    "template_version": 1,
                },
            ),
            _final("L1 已确认，跳过。"),
        ]
    )
    agent_api["state"].agent_manager.provider_factory = lambda cfg: provider
    job = _start(client, "annotate_vertebra", vertebra="L1")
    done = _wait_job(client, job["id"])
    assert done["status"] == "completed"
    assert done["result"]["drafts"] == []
    assert done["result"]["history_recorded"] is False
    assert done["result"]["warnings"]
    assert "已确认记录未覆盖" in done["result"]["warnings"][0]
    saved = _context(client)["frame_detail"]["vertebrae"]["L1"]
    assert saved["review_state"] == "confirmed"
    assert saved["source"] == "human"
    assert saved["centroid"] == original["centroid"]
    assert saved["angle_deg"] == original["angle_deg"]


def test_repeat_job_is_blind_and_writes_repeat_scope_only(agent_api):
    client = agent_api["client"]
    _configure(client)
    subject = agent_api["subject"]
    session = Session(subject)
    session.open_image(agent_api["series"] / "R01.jpg", 160, 120)
    template = session.template("L1")
    assert template is not None
    from lumbarlabel.core.models import Measurement, Transform

    primary = Measurement.from_template(
        template, Transform(cx=66, cy=46, lam=0.9, phi_deg=0)
    )
    primary.review_state = "confirmed"
    primary.source = "human"
    session.add_measurement(primary)

    provider = FakeProvider(
        [
            _tool_call("c1", "get_frame_context", {}),
            _tool_call(
                "c2",
                "save_draft",
                {
                    "vertebra": "L1",
                    "cx": 70,
                    "cy": 50,
                    "lam": 0.8,
                    "phi_deg": 0,
                    "template_version": 1,
                },
            ),
            _final("已保存盲标草稿"),
        ]
    )
    agent_api["state"].agent_manager.provider_factory = lambda cfg: provider
    job = _start(
        client,
        "annotate_vertebra",
        vertebra="L1",
        repeat="R2",
    )
    done = _wait_job(client, job["id"])
    assert done["status"] == "completed", done
    assert len(done["result"]["drafts"]) == 1
    # The model only saw hidden repeat context, never primary annotations.
    tool_result = provider.calls[1][-1]["content"]
    assert '"existing_hidden":true' in tool_result
    assert '"annotations":{}' in tool_result
    assert '"66' not in tool_result
    ctx = _context(client, repeat="R2")
    assert ctx["frame_detail"]["vertebrae"]["L1"]["review_state"] == "draft"
    assert ctx["frame_detail"]["vertebrae"]["L1"]["source"] == "llm"
    session2 = Session(subject)
    repeat_frame = session2.store.load_repeat(
        agent_api["series"] / "R01.jpg", "R2", 160, 120
    )
    assert repeat_frame.vertebrae["L1"].review_state == "draft"
    assert repeat_frame.vertebrae["L1"].source == "llm"
    # Primary record untouched.
    primary_after = _context(client)["frame_detail"]["vertebrae"]["L1"]
    assert primary_after["review_state"] == "confirmed"
    assert primary_after["source"] == "human"


def test_agent_job_cancel_keeps_partial_status_clean(agent_api):
    client = agent_api["client"]
    _configure(client)
    gate = threading.Event()
    provider = FakeProvider(
        [
            _tool_call(
                "c1",
                "save_draft",
                {
                    "vertebra": "L1",
                    "cx": 70,
                    "cy": 50,
                    "lam": 0.8,
                    "phi_deg": 0,
                    "template_version": 1,
                },
            ),
            _final("不应到达"),
        ],
        gate=gate,
    )
    agent_api["state"].agent_manager.provider_factory = lambda cfg: provider
    job = _start(client, "annotate_vertebra", vertebra="L1")
    cancel = client.post(f"/api/agent/jobs/{job['id']}/cancel", {})
    assert cancel.status == 200
    gate.set()
    done = _wait_job(client, job["id"])
    assert done["status"] == "cancelled"
    assert done["result"]["drafts"] == []
    assert _context(client)["frame_detail"]["vertebrae"] == {}


def test_agent_rejects_second_active_job_for_subject(agent_api):
    client = agent_api["client"]
    _configure(client)
    gate = threading.Event()
    provider = FakeProvider([_final("done")], gate=gate)
    agent_api["state"].agent_manager.provider_factory = lambda cfg: provider
    job = _start(client, "review")
    busy = client.post(
        "/api/agent/jobs",
        {
            "subject": "0001",
            "series": "高剂量X线",
            "frame": "R01.jpg",
            "task": "review",
        },
    )
    assert busy.status == 409
    gate.set()
    _wait_job(client, job["id"])


def test_annotate_frame_mark_missing_and_undo_group(agent_api):
    client = agent_api["client"]
    _configure(client)
    provider = FakeProvider(
        [
            _tool_call(
                "c1",
                "save_draft",
                {
                    "vertebra": "L1",
                    "cx": 70,
                    "cy": 50,
                    "lam": 0.8,
                    "phi_deg": 0,
                    "template_version": 1,
                },
            ),
            _tool_call(
                "c2",
                "mark_missing",
                {"vertebra": "L2", "reason": "occluded", "note": "重叠"},
            ),
            _final("已保存 L1，L2 标记缺失。"),
        ]
    )
    agent_api["state"].agent_manager.provider_factory = lambda cfg: provider
    job = _start(client, "annotate_frame")
    done = _wait_job(client, job["id"])
    assert done["status"] == "completed", done
    assert len(done["result"]["drafts"]) == 1
    assert done["result"]["drafts"][0]["vertebra"] == "L1"
    assert len(done["result"]["missing"]) == 1
    assert done["result"]["missing"][0]["vertebra"] == "L2"
    assert done["result"]["missing"][0]["reason"] == "occluded"
    assert done["result"]["history_label"] == "Agent：草稿"
    ctx = _context(client)
    assert ctx["frame_detail"]["vertebrae"]["L1"]["review_state"] == "draft"
    assert ctx["frame_detail"]["missing"]["L2"]["reason"] == "occluded"
    assert ctx["frame_detail"]["missing"]["L2"]["review_state"] == "draft"
    undone = client.post("/api/history/undo", {"subject": "0001"})
    assert undone.status == 200
    ctx = _context(client)
    assert ctx["frame_detail"]["vertebrae"] == {}
    assert ctx["frame_detail"]["missing"] == {}


def test_provider_failure_marks_job_failed(agent_api):
    from lumbarlabel.core.agent import ProviderError

    client = agent_api["client"]
    _configure(client)

    class FailingProvider:
        def chat(self, messages, tools, *, timeout=90):
            raise ProviderError("模型服务认证失败，请检查 API Key")

    agent_api["state"].agent_manager.provider_factory = lambda cfg: FailingProvider()
    job = _start(client, "review")
    done = _wait_job(client, job["id"])
    assert done["status"] == "failed"
    assert "认证失败" in (done["error"] or "")
    assert done["result"]["history_recorded"] is False


def test_config_clear_key_and_token_auth(agent_api, monkeypatch):
    client = agent_api["client"]
    _configure(client)
    cleared = client.post("/api/agent/config", {"clear_api_key": True})
    assert cleared.status == 200
    body = cleared.json()
    assert body["has_api_key"] is False
    assert body["key_source"] == "none"

    monkeypatch.setenv("LUMBARLABEL_API_TOKEN", "agent-token-123")
    assert client.get("/api/agent/config").status == 401
    assert client.get("/api/agent/config", {"token": "agent-token-123"}).status == 200
    unauthorized = client.post("/api/agent/config", {})
    assert unauthorized.status == 401
    authorized = client.post("/api/agent/config?token=agent-token-123", {"enabled": False})
    assert authorized.status == 200
    assert authorized.json()["enabled"] is False


def test_track_tool_is_read_only_and_blocked_in_repeat(agent_api):
    client = agent_api["client"]
    _configure(client)
    primary_provider = FakeProvider(
        [
            _tool_call("t1", "track_from_previous", {"vertebrae": ["L1"]}),
            _final("已检查跟踪初值。"),
        ]
    )
    agent_api["state"].agent_manager.provider_factory = lambda cfg: primary_provider
    primary_job = _start(client, "annotate_vertebra", vertebra="L1")
    primary_done = _wait_job(client, primary_job["id"])
    assert primary_done["status"] == "completed"
    assert "track_from_previous" in primary_provider.tool_names[0]
    assert all(event["status"] == "done" for event in primary_done["events"])
    assert primary_done["result"]["drafts"] == []

    repeat_provider = FakeProvider(
        [
            _tool_call("t2", "track_from_previous", {"vertebrae": ["L1"]}),
            _final("盲标内未使用主标注。"),
        ]
    )
    agent_api["state"].agent_manager.provider_factory = lambda cfg: repeat_provider
    repeat_job = _start(client, "annotate_vertebra", vertebra="L1", repeat="R2")
    repeat_done = _wait_job(client, repeat_job["id"])
    assert repeat_done["status"] == "completed"
    assert "track_from_previous" not in repeat_provider.tool_names[0]
    assert any(event["status"] == "error" for event in repeat_done["events"])


def test_track_frames_job_batches_drafts_and_groups_undo(agent_api):
    client = agent_api["client"]
    _configure(client)
    subject = agent_api["subject"]
    session = Session(subject)
    session.open_image(agent_api["series"] / "R01.jpg", 160, 120)
    template = session.template("L1")
    assert template is not None
    from lumbarlabel.core.models import Measurement, Transform

    anchor = Measurement.from_template(
        template, Transform(cx=70, cy=50, lam=0.8, phi_deg=0)
    )
    anchor.review_state = "confirmed"
    anchor.source = "human"
    session.add_measurement(anchor)

    def draft_turn(call_id: str):
        return _tool_call(
            call_id,
            "save_draft",
            {
                "vertebra": "L1",
                "cx": 70,
                "cy": 50,
                "lam": 0.8,
                "phi_deg": 0,
                "template_version": 1,
            },
        )

    provider = FakeProvider(
        [
            _tool_call("f1a", "track_from_previous", {"vertebrae": ["L1"]}),
            draft_turn("f1b"),
            _final("R02 已处理"),
            _tool_call("f2a", "track_from_previous", {"vertebrae": ["L1"]}),
            draft_turn("f2b"),
            _final("R03 已处理"),
        ]
    )
    agent_api["state"].agent_manager.provider_factory = lambda cfg: provider
    job = _start(client, "track_frames", frame_count=2)
    assert job["frame_count"] == 2
    assert job["target_frames"] == ["R02.jpg", "R03.jpg"]
    done = _wait_job(client, job["id"])
    assert done["status"] == "completed", done
    assert len(done["result"]["frames"]) == 2
    assert [item["frame"] for item in done["result"]["drafts"]] == [
        "R02.jpg",
        "R03.jpg",
    ]
    assert done["result"]["history_label"] == "Agent：批量跟踪草稿"
    assert all("R02.jpg" in json.dumps(call, ensure_ascii=False) or "R03.jpg" in json.dumps(call, ensure_ascii=False) for call in provider.calls)
    calls = _context(client, frame="R02.jpg")
    assert calls["frame_detail"]["vertebrae"]["L1"]["review_state"] == "draft"
    calls3 = _context(client, frame="R03.jpg")
    assert calls3["frame_detail"]["vertebrae"]["L1"]["review_state"] == "draft"
    # Anchor frame untouched.
    assert _context(client, frame="R01.jpg")["frame_detail"]["vertebrae"]["L1"]["review_state"] == "confirmed"
    # One undo entry rolls back every frame in the batch.
    undone = client.post("/api/history/undo", {"subject": "0001"})
    assert undone.status == 200
    assert _context(client, frame="R02.jpg")["frame_detail"]["vertebrae"] == {}
    assert _context(client, frame="R03.jpg")["frame_detail"]["vertebrae"] == {}
    assert _context(client, frame="R01.jpg")["frame_detail"]["vertebrae"]["L1"]["review_state"] == "confirmed"


def test_track_frames_skips_existing_and_rejects_repeat_or_end_of_series(agent_api):
    client = agent_api["client"]
    _configure(client)
    # R02 already has a confirmed L1; only L2 is pending. R03 has no annotation.
    subject = agent_api["subject"]
    session = Session(subject)
    session.open_image(agent_api["series"] / "R02.jpg", 160, 120)
    template = session.template("L1")
    assert template is not None
    from lumbarlabel.core.models import Measurement, Transform

    measurement = Measurement.from_template(
        template, Transform(cx=66, cy=46, lam=0.9, phi_deg=0)
    )
    measurement.review_state = "confirmed"
    measurement.source = "human"
    session.add_measurement(measurement)

    # Last frame cannot start a batch.
    end_job = client.post(
        "/api/agent/jobs",
        {
            "subject": "0001",
            "series": "高剂量X线",
            "frame": "R03.jpg",
            "task": "track_frames",
            "frame_count": 2,
        },
    )
    assert end_job.status == 400

    repeat_job = client.post(
        "/api/agent/jobs",
        {
            "subject": "0001",
            "series": "高剂量X线",
            "frame": "R01.jpg",
            "task": "track_frames",
            "frame_count": 1,
            "repeat": "R2",
        },
    )
    assert repeat_job.status == 400

    provider = FakeProvider(
        [
            _final("已处理"),
            _final("已处理"),
        ]
    )
    agent_api["state"].agent_manager.provider_factory = lambda cfg: provider
    job = _start(client, "track_frames", frame_count=2)
    done = _wait_job(client, job["id"])
    assert done["status"] == "completed", done
    # Confirmed L1 on R02 untouched; nothing drafted for L1 there.
    assert _context(client, frame="R02.jpg")["frame_detail"]["vertebrae"]["L1"]["review_state"] == "confirmed"
    assert done["result"]["drafts"] == []


def test_openai_compatible_http_provider_end_to_end(agent_api):
    from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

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

        def do_GET(self):  # noqa: N802
            if self.path.rstrip("/").endswith("/models"):
                calls.append({"kind": "models", "auth": self.headers.get("Authorization")})
                self._json(200, {"data": [{"id": "http-vision"}]})
            else:
                self._json(404, {"error": {"message": "not found"}})

        def do_POST(self):  # noqa: N802
            length = int(self.headers.get("Content-Length", "0"))
            body = json.loads(self.rfile.read(length).decode("utf-8"))
            calls.append(
                {
                    "kind": "chat",
                    "auth": self.headers.get("Authorization"),
                    "body": body,
                }
            )
            tool_msgs = [m for m in body.get("messages", []) if m.get("role") == "tool"]
            if not tool_msgs:
                msg = {
                    "role": "assistant",
                    "content": None,
                    "tool_calls": [
                        {
                            "id": "http_call_1",
                            "type": "function",
                            "function": {
                                "name": "save_draft",
                                "arguments": json.dumps(
                                    {
                                        "vertebra": "L1",
                                        "cx": 70,
                                        "cy": 50,
                                        "lam": 0.8,
                                        "phi_deg": 0,
                                        "template_version": 1,
                                    }
                                ),
                            },
                        }
                    ],
                }
            else:
                msg = {"role": "assistant", "content": "HTTP 草稿已保存"}
            self._json(
                200,
                {
                    "choices": [{"message": msg}],
                    "usage": {
                        "prompt_tokens": 11,
                        "completion_tokens": 7,
                        "total_tokens": 18,
                    },
                },
            )

    server = ThreadingHTTPServer(("127.0.0.1", 0), Handler)
    thread = threading.Thread(target=server.serve_forever, daemon=True)
    thread.start()
    host, port = server.server_address[:2]
    base_url = f"http://{host}:{port}/v1"
    try:
        client = agent_api["client"]
        cfg = client.post(
            "/api/agent/config",
            {
                "enabled": True,
                "base_url": base_url,
                "model": "http-vision",
                "api_key": "http-secret",
                "max_steps": 4,
            },
        )
        assert cfg.status == 200, cfg.body

        test = client.post("/api/agent/test", {})
        assert test.status == 200
        payload = test.json()
        assert payload["ok"] is True
        assert payload["models"] == ["http-vision"]
        assert payload["model_available"] is True
        assert calls[0]["kind"] == "models"
        assert calls[0]["auth"] == "Bearer http-secret"

        job = _start(client, "annotate_vertebra", vertebra="L1")
        done = _wait_job(client, job["id"])
        assert done["status"] == "completed", done
        assert len(done["result"]["drafts"]) == 1
        chat_calls = [item for item in calls if item["kind"] == "chat"]
        # Once the target vertebra is saved, annotate_vertebra stops without
        # spending another model call on a redundant final turn.
        assert len(chat_calls) == 1
        first_body = chat_calls[0]["body"]
        assert first_body["model"] == "http-vision"
        assert chat_calls[0]["auth"] == "Bearer http-secret"
        assert any(
            tool["function"]["name"] == "save_draft"
            for tool in first_body["tools"]
        )
        assert done["result"]["message"] == "已保存 L1 草稿"
        assert done["result"]["usage"]["total_tokens"] == 18
    finally:
        server.shutdown()
        server.server_close()
        thread.join(timeout=5)


def test_agent_config_base_url_change_clears_saved_key(agent_api):
    client = agent_api["client"]
    _configure(client)
    cfg = client.get("/api/agent/config").json()
    assert cfg["has_api_key"] is True
    changed = client.post(
        "/api/agent/config",
        {"base_url": "http://127.0.0.1:10/v1"},
    )
    assert changed.status == 200
    body = changed.json()
    assert body["base_url"] == "http://127.0.0.1:10/v1"
    assert body["has_api_key"] is False
    assert body["key_source"] == "none"
    # Providing a new key together with the new base URL keeps that new key.
    updated = client.post(
        "/api/agent/config",
        {"base_url": "http://127.0.0.1:11/v1", "api_key": "new-key"},
    )
    assert updated.status == 200
    assert updated.json()["has_api_key"] is True
    # Changing only the model keeps the saved key.
    kept = client.post("/api/agent/config", {"model": "other-model"})
    assert kept.status == 200
    assert kept.json()["has_api_key"] is True


def test_agent_provider_errors_redact_secret_key(agent_api):
    from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

    secret = "sk-very-secret-audit-key"
    seen: list[dict] = []

    class Handler(BaseHTTPRequestHandler):
        protocol_version = "HTTP/1.1"

        def log_message(self, fmt, *args):
            pass

        def _fail(self):
            payload = {
                "error": {
                    "message": (
                        f"invalid key {secret} Authorization: Bearer {secret}"
                    )
                }
            }
            data = json.dumps(payload).encode("utf-8")
            self.send_response(401)
            self.send_header("Content-Type", "application/json")
            self.send_header("Content-Length", str(len(data)))
            self.end_headers()
            self.wfile.write(data)

        def do_GET(self):  # noqa: N802
            seen.append({"path": self.path, "auth": self.headers.get("Authorization")})
            self._fail()

        def do_POST(self):  # noqa: N802
            length = int(self.headers.get("Content-Length", "0"))
            self.rfile.read(length)
            seen.append({"path": self.path, "auth": self.headers.get("Authorization")})
            self._fail()

    server = ThreadingHTTPServer(("127.0.0.1", 0), Handler)
    server.daemon_threads = True
    thread = threading.Thread(target=server.serve_forever, daemon=True)
    thread.start()
    host, port = server.server_address[:2]
    base_url = f"http://{host}:{port}/v1"
    client = agent_api["client"]
    try:
        cfg = client.post(
            "/api/agent/config",
            {
                "enabled": True,
                "base_url": base_url,
                "model": "vision",
                "api_key": secret,
                "max_steps": 2,
            },
        )
        assert cfg.status == 200, cfg.body
        for response in (
            client.post("/api/agent/test", {}),
            client.post(
                "/api/agent/test_capabilities",
                {"base_url": base_url, "model": "vision", "api_key": secret},
            ),
        ):
            assert response.status == 200, response.body
            body = response.json()
            assert body["ok"] is False
            text = json.dumps(body, ensure_ascii=False)
            assert secret not in text
            assert "Bearer " + secret not in text

        # A failing job error is redacted as well.
        job = _start(client, "annotate_vertebra", vertebra="L1")
        done = _wait_job(client, job["id"])
        assert done["status"] == "failed"
        text = json.dumps(done, ensure_ascii=False)
        assert secret not in text
        assert "Bearer " + secret not in text
    finally:
        server.shutdown()
        server.server_close()
        thread.join(timeout=5)


def test_agent_test_and_capabilities_never_fallback_saved_key_for_new_base_url(agent_api):
    from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

    saved_secret = "saved-secret-key"
    auth_headers: list[str | None] = []

    class Handler(BaseHTTPRequestHandler):
        protocol_version = "HTTP/1.1"

        def log_message(self, fmt, *args):
            pass

        def _json(self, payload: dict):
            data = json.dumps(payload).encode("utf-8")
            self.send_response(200)
            self.send_header("Content-Type", "application/json")
            self.send_header("Content-Length", str(len(data)))
            self.end_headers()
            self.wfile.write(data)

        def do_GET(self):  # noqa: N802
            auth_headers.append(self.headers.get("Authorization"))
            self._json({"data": [{"id": "vision"}]})

        def do_POST(self):  # noqa: N802
            auth_headers.append(self.headers.get("Authorization"))
            length = int(self.headers.get("Content-Length", "0"))
            self.rfile.read(length)
            self._json(
                {
                    "choices": [
                        {
                            "message": {
                                "role": "assistant",
                                "content": None,
                                "tool_calls": [
                                    {
                                        "id": "c1",
                                        "type": "function",
                                        "function": {
                                            "name": "report_shape_color",
                                            "arguments": json.dumps({"color": "red"}),
                                        },
                                    }
                                ],
                            }
                        }
                    ],
                    "usage": {
                        "prompt_tokens": 1,
                        "completion_tokens": 1,
                        "total_tokens": 2,
                    },
                }
            )

    server = ThreadingHTTPServer(("127.0.0.1", 0), Handler)
    server.daemon_threads = True
    thread = threading.Thread(target=server.serve_forever, daemon=True)
    thread.start()
    host, port = server.server_address[:2]
    new_base_url = f"http://{host}:{port}/v1"
    client = agent_api["client"]
    try:
        _configure(client)
        # Configured key is saved for the previous base URL.
        cfg = client.post(
            "/api/agent/config",
            {
                "enabled": True,
                "base_url": "http://127.0.0.1:9/v1",
                "model": "vision",
                "api_key": saved_secret,
            },
        )
        assert cfg.status == 200
        test = client.post(
            "/api/agent/test",
            {"base_url": new_base_url},
        )
        assert test.status == 200, test.body
        assert test.json()["ok"] is True
        assert auth_headers[-1] is None

        caps = client.post(
            "/api/agent/test_capabilities",
            {"base_url": new_base_url, "model": "vision"},
        )
        assert caps.status == 200, caps.body
        assert caps.json()["ok"] is True
        assert auth_headers[-1] is None

        # Same base URL may reuse the saved key: configure the local test
        # endpoint with the secret, then verify the outgoing Authorization header.
        same_cfg = client.post(
            "/api/agent/config",
            {
                "enabled": True,
                "base_url": new_base_url,
                "model": "vision",
                "api_key": saved_secret,
            },
        )
        assert same_cfg.status == 200
        auth_headers.clear()
        same = client.post(
            "/api/agent/test",
            {"base_url": new_base_url},
        )
        assert same.status == 200
        assert same.json()["ok"] is True
        assert auth_headers[-1] == f"Bearer {saved_secret}"
    finally:
        server.shutdown()
        server.server_close()
        thread.join(timeout=5)


def test_agent_track_preflight_rejects_repeat_scope(agent_api):
    client = agent_api["client"]
    res = client.get(
        "/api/agent/track_preflight",
        {
            "subject": "0001",
            "series": "高剂量X线",
            "frame": "R01.jpg",
            "repeat": "R2",
        },
    )
    assert res.status == 400
    assert "repeat" in json.dumps(res.json(), ensure_ascii=False).lower()


def test_agent_repeat_job_excludes_qc_tool_and_blocks_human_draft_overwrite(agent_api):
    client = agent_api["client"]
    _configure(client)
    subject = agent_api["subject"]
    # Create a human draft on L1 that the agent must not overwrite.
    session = Session(subject)
    image = agent_api["series"] / "R01.jpg"
    session.open_image(image, 160, 120)
    template = session.template("L1")
    from lumbarlabel.core.models import Measurement, Transform

    human = Measurement.from_template(
        template, Transform(cx=60, cy=45, lam=0.8, phi_deg=0)
    )
    human.review_state = "draft"
    human.source = "human"
    session.add_measurement(human)

    provider = FakeProvider(
        [
            _tool_call(
                "w1",
                "save_draft",
                {
                    "vertebra": "L1",
                    "cx": 70,
                    "cy": 50,
                    "lam": 0.8,
                    "phi_deg": 0,
                    "template_version": 1,
                },
            ),
            _final("结束"),
        ]
    )
    agent_api["state"].agent_manager.provider_factory = lambda cfg: provider
    job = _start(client, "annotate_vertebra", vertebra="L1")
    done = _wait_job(client, job["id"])
    assert done["status"] == "completed", done
    assert any("人工草稿" in warning for warning in done["result"]["warnings"])
    saved = _context(client)["frame_detail"]["vertebrae"]["L1"]
    assert saved["review_state"] == "draft"
    assert saved["source"] == "human"
    assert saved["centroid"] == [60.0, 45.0]

    # A repeat job must not receive the primary-QC tool at all.
    repeat_provider = FakeProvider(
        [
            _tool_call("q1", "get_qc_issues", {}),
            _final("结束"),
        ]
    )
    agent_api["state"].agent_manager.provider_factory = lambda cfg: repeat_provider
    repeat_job = _start(client, "review", repeat="R2")
    repeat_done = _wait_job(client, repeat_job["id"])
    assert repeat_done["status"] == "completed"
    assert "get_qc_issues" not in repeat_provider.tool_names[0]
    assert any(event["status"] == "error" for event in repeat_done["events"])


def test_agent_cancel_interrupts_blocking_http_request(agent_api):
    from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

    arrived = threading.Event()

    class SlowHandler(BaseHTTPRequestHandler):
        protocol_version = "HTTP/1.1"

        def log_message(self, fmt, *args):
            pass

        def do_POST(self):  # noqa: N802
            length = int(self.headers.get("Content-Length", "0"))
            self.rfile.read(length)
            arrived.set()
            time.sleep(5)
            data = json.dumps({"choices": [{"message": {"role": "assistant", "content": "late"}}]}).encode()
            try:
                self.send_response(200)
                self.send_header("Content-Type", "application/json")
                self.send_header("Content-Length", str(len(data)))
                self.end_headers()
                self.wfile.write(data)
            except OSError:
                pass

    server = ThreadingHTTPServer(("127.0.0.1", 0), SlowHandler)
    server.daemon_threads = True
    thread = threading.Thread(target=server.serve_forever, daemon=True)
    thread.start()
    host, port = server.server_address[:2]
    client = agent_api["client"]
    try:
        cfg = client.post(
            "/api/agent/config",
            {
                "enabled": True,
                "base_url": f"http://{host}:{port}/v1",
                "model": "slow",
                "api_key": "key",
                "timeout_s": 30,
            },
        )
        assert cfg.status == 200
        job = _start(client, "review")
        assert arrived.wait(3.0)
        cancel = client.post(f"/api/agent/jobs/{job['id']}/cancel", {})
        assert cancel.status == 200
        done = _wait_job(client, job["id"], timeout=3.0)
        assert done["status"] == "cancelled"
        assert done["error"] == "已取消"
    finally:
        server.shutdown()
        server.server_close()
        thread.join(timeout=1)


def test_agent_step_limit_flag_only_set_when_steps_actually_exhausted(agent_api):
    client = agent_api["client"]
    _configure(client)
    # Review tasks cap at min(max_steps, 4). With max_steps=2 and a tool call
    # on step 1 followed by a normal final message on step 2, step == max_steps
    # but the step limit was NOT exhausted.
    cfg = client.post(
        "/api/agent/config",
        {"enabled": True, "max_steps": 2},
    )
    assert cfg.status == 200
    normal = FakeProvider(
        [
            _tool_call(
                "c1",
                "get_frame_context",
                {"subject": "0001", "series": "高剂量X线", "frame": "R01.jpg"},
            ),
            _final("复核完成"),
        ]
    )
    agent_api["state"].agent_manager.provider_factory = lambda _cfg: normal
    job = _start(client, "review")
    done = _wait_job(client, job["id"])
    assert done["status"] == "completed"
    assert done["step"] == 2
    assert done["max_steps"] == 2
    assert done["step_limit_reached"] is False
    assert not any("达到最大步骤上限" in w for w in done["result"]["warnings"])

    exhausted_provider = FakeProvider(
        [
            _tool_call(
                "e1",
                "get_frame_context",
                {"subject": "0001", "series": "高剂量X线", "frame": "R01.jpg"},
            ),
            _tool_call(
                "e2",
                "get_frame_context",
                {"subject": "0001", "series": "高剂量X线", "frame": "R01.jpg"},
            ),
        ]
    )
    agent_api["state"].agent_manager.provider_factory = lambda _cfg: exhausted_provider
    job2 = _start(client, "review")
    done2 = _wait_job(client, job2["id"])
    assert done2["status"] == "completed"
    assert done2["step"] == 2
    assert done2["step_limit_reached"] is True
    assert any("达到最大步骤上限" in w for w in done2["result"]["warnings"])


def test_agent_cancel_queued_job_stays_cancelled_and_terminal_cancel_is_noop(agent_api):
    from lumbarlabel.core.agent import AgentJob

    client = agent_api["client"]
    _configure(client)
    manager = agent_api["state"].agent_manager
    config = manager.config()
    job = AgentJob(
        id="queued-cancel-test",
        subject="0001",
        series="高剂量X线",
        frame="R01.jpg",
        repeat=None,
        task="review",
        vertebra=None,
        created_at=time.time(),
        max_steps=4,
    )
    with manager._jobs_lock:
        manager._jobs[job.id] = job
    # Cancel while queued, then run the worker body; finally must not turn it
    # into a completed job.
    snap = manager.cancel_job(job.id)
    assert snap is not None and snap["status"] == "cancelled"
    manager._run_job(job, config)
    done = manager.get_job(job.id)
    assert done is not None
    assert done["status"] == "cancelled"
    assert done["error"] == "已取消"

    # Cancelling an already completed job is an idempotent no-op.
    terminal = AgentJob(
        id="completed-cancel-test",
        subject="0001",
        series="高剂量X线",
        frame="R01.jpg",
        repeat=None,
        task="review",
        vertebra=None,
        created_at=time.time(),
        max_steps=4,
        status="completed",
        finished_at=time.time(),
    )
    with manager._jobs_lock:
        manager._jobs[terminal.id] = terminal
    terminal_snap = manager.cancel_job(terminal.id)
    assert terminal_snap is not None
    assert terminal_snap["status"] == "completed"
    assert terminal_snap["cancel_requested"] is False
