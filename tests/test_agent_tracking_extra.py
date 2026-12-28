"""Edge-case tests for built-in agent multi-frame tracking batches."""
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
from lumbarlabel.core.models import (
    MissingRecord,
    Measurement,
    Template,
    Transform,
)
from lumbarlabel.core.session import Session


class Response:
    def __init__(self, status: int, headers: dict[str, str], body: bytes) -> None:
        self.status = status
        self.headers = headers
        self.body = body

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
    def __init__(self, turns: list[dict]) -> None:
        self.turns = list(turns)
        self.calls: list[list[dict]] = []
        self.tool_names: list[list[str]] = []

    def chat(self, messages, tools, *, timeout=90):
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


class GatedProvider(FakeProvider):
    """Blocks on the first chat call of the second frame until released."""

    def __init__(self, turns: list[dict], *, block_call: int) -> None:
        super().__init__(turns)
        self.block_call = block_call
        self.call_count = 0
        self.entered_gate = threading.Event()
        self.release_gate = threading.Event()

    def chat(self, messages, tools, *, timeout=90):
        self.call_count += 1
        if self.call_count == self.block_call:
            self.entered_gate.set()
            if not self.release_gate.wait(timeout=5):
                raise AssertionError("test gate was not released")
        return super().chat(messages, tools, timeout=timeout)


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


def _wait_job(client: Client, job_id: str, timeout: float = 8.0) -> dict:
    deadline = time.time() + timeout
    while time.time() < deadline:
        res = client.get(f"/api/agent/jobs/{job_id}")
        assert res.status == 200, res.body
        job = res.json()
        if job["status"] not in {"queued", "running"}:
            return job
        time.sleep(0.03)
    raise AssertionError(f"job did not finish: {job}")


def _context(client: Client, frame: str = "R01.jpg") -> dict:
    res = client.get(
        "/api/context",
        {"subject": "0001", "series": "高剂量X线", "frame": frame},
    )
    assert res.status == 200, res.body
    return res.json()


def _confirmed_measurement(
    template: Template, vertebra: str, *, cx: float = 70, cy: float = 50
) -> Measurement:
    measurement = Measurement.from_template(
        template, Transform(cx=cx, cy=cy, lam=0.8, phi_deg=0)
    )
    measurement.vertebra = vertebra
    measurement.review_state = "confirmed"
    measurement.source = "human"
    return measurement


def test_track_frames_all_recorded_targets_are_skipped_without_model_calls(agent_api):
    client = agent_api["client"]
    _configure(client)
    subject = agent_api["subject"]
    series = agent_api["series"]

    # R02: existing confirmed annotations plus a confirmed missing record.
    session2 = Session(subject)
    session2.open_image(series / "R02.jpg", 160, 120)
    template = session2.template("L1")
    assert template is not None
    for index, level in enumerate(["L1", "L2", "L3", "L4", "L5"]):
        session2.add_measurement(
            _confirmed_measurement(template, level, cx=70 + index, cy=50 + index)
        )
    session2.mark_missing(
        MissingRecord(
            vertebra="S1",
            reason="occluded",
            review_state="confirmed",
            source="human",
        )
    )

    # R03: two confirmed annotations plus missing records for the rest.
    session3 = Session(subject)
    session3.open_image(series / "R03.jpg", 160, 120)
    for index, level in enumerate(["L1", "L2"]):
        session3.add_measurement(
            _confirmed_measurement(template, level, cx=68 + index, cy=48 + index)
        )
    for level in ["L3", "L4", "L5", "S1"]:
        session3.mark_missing(
            MissingRecord(
                vertebra=level,
                reason="out_of_view",
                review_state="confirmed",
                source="human",
            )
        )

    provider = FakeProvider([_final("不应调用模型")])
    agent_api["state"].agent_manager.provider_factory = lambda cfg: provider
    job = _start(client, "track_frames", frame_count=2)
    done = _wait_job(client, job["id"])

    assert done["status"] == "completed", done
    assert provider.calls == []
    assert done["result"]["drafts"] == []
    assert done["result"]["missing"] == []
    assert done["result"]["history_recorded"] is False
    assert done["result"]["frames"] == [
        {
            "frame": "R02.jpg",
            "pending": [],
            "drafts": 0,
            "missing": 0,
            "skipped": True,
        },
        {
            "frame": "R03.jpg",
            "pending": [],
            "drafts": 0,
            "missing": 0,
            "skipped": True,
        },
    ]
    skip_events = [event for event in done["events"] if event["kind"] == "status"]
    assert [event["title"] for event in skip_events] == [
        "跳过 R02.jpg",
        "跳过 R03.jpg",
    ]

    # Existing confirmed records are untouched.
    ctx2 = _context(client, frame="R02.jpg")
    assert ctx2["frame_detail"]["vertebrae"]["L1"]["review_state"] == "confirmed"
    assert ctx2["frame_detail"]["vertebrae"]["L1"]["source"] == "human"
    assert ctx2["frame_detail"]["missing"]["S1"]["review_state"] == "confirmed"
    ctx3 = _context(client, frame="R03.jpg")
    assert ctx3["frame_detail"]["vertebrae"]["L2"]["review_state"] == "confirmed"
    assert ctx3["frame_detail"]["missing"]["L3"]["reason"] == "out_of_view"


def test_track_frames_cancel_mid_batch_keeps_first_frame_and_groups_undo(agent_api):
    client = agent_api["client"]
    _configure(client)
    subject = agent_api["subject"]
    series = agent_api["series"]

    session = Session(subject)
    session.open_image(series / "R01.jpg", 160, 120)
    template = session.template("L1")
    assert template is not None
    anchor = _confirmed_measurement(template, "L1")
    session.add_measurement(anchor)

    draft = {
        "vertebra": "L1",
        "cx": 70,
        "cy": 50,
        "lam": 0.8,
        "phi_deg": 0,
        "template_version": 1,
    }
    # Frame 1 (R02): track + save draft + final = 3 calls. Call 4 starts R03.
    provider = GatedProvider(
        [
            _tool_call("f1a", "track_from_previous", {"vertebrae": ["L1"]}),
            _tool_call("f1b", "save_draft", draft),
            _final("R02 已处理"),
        ],
        block_call=4,
    )
    agent_api["state"].agent_manager.provider_factory = lambda cfg: provider
    job = _start(client, "track_frames", frame_count=2)
    assert job["target_frames"] == ["R02.jpg", "R03.jpg"]

    assert provider.entered_gate.wait(timeout=5), "second frame was never reached"
    cancel = client.post(f"/api/agent/jobs/{job['id']}/cancel", {})
    assert cancel.status == 200, cancel.body
    provider.release_gate.set()
    done = _wait_job(client, job["id"])

    assert done["status"] == "cancelled", done
    assert done["error"] == "已取消"
    assert [item["frame"] for item in done["result"]["drafts"]] == ["R02.jpg"]
    assert done["result"]["drafts"][0]["vertebra"] == "L1"
    assert done["result"]["history_recorded"] is True
    assert done["result"]["history_label"] == "Agent：批量跟踪草稿"
    frames = {item["frame"]: item for item in done["result"]["frames"]}
    assert frames["R02.jpg"]["drafts"] == 1
    assert frames["R02.jpg"]["skipped"] is False
    assert frames["R03.jpg"]["drafts"] == 0

    # First frame's draft survived, second frame has no writes, anchor intact.
    assert _context(client, frame="R02.jpg")["frame_detail"]["vertebrae"]["L1"][
        "review_state"
    ] == "draft"
    assert _context(client, frame="R03.jpg")["frame_detail"]["vertebrae"] == {}
    assert _context(client, frame="R01.jpg")["frame_detail"]["vertebrae"]["L1"][
        "review_state"
    ] == "confirmed"

    # Single grouped undo removes the partial batch write cleanly.
    history = client.get("/api/history", {"subject": "0001"}).json()
    assert history["can_undo"] is True
    assert history["undo_label"] == "Agent：批量跟踪草稿"
    undone = client.post("/api/history/undo", {"subject": "0001"})
    assert undone.status == 200, undone.body
    assert _context(client, frame="R02.jpg")["frame_detail"]["vertebrae"] == {}
    assert _context(client, frame="R03.jpg")["frame_detail"]["vertebrae"] == {}
    assert _context(client, frame="R01.jpg")["frame_detail"]["vertebrae"]["L1"][
        "review_state"
    ] == "confirmed"


def test_track_frames_frame_count_clamps_and_limits_to_remaining_frames(agent_api):
    client = agent_api["client"]
    _configure(client)
    series = agent_api["series"]
    # Extend the synthetic series to 12 frames to exercise MAX_TRACK_FRAMES.
    for index in range(4, 13):
        _make_image(series / f"R{index:02d}.jpg")

    provider = FakeProvider([_final("已处理") for _ in range(20)])
    agent_api["state"].agent_manager.provider_factory = lambda cfg: provider

    # Requested count above MAX_TRACK_FRAMES (10) is clamped to 10.
    job = _start(client, "track_frames", frame_count=99)
    assert job["frame_count"] == 10
    assert job["target_frames"] == [f"R{index:02d}.jpg" for index in range(2, 12)]
    done = _wait_job(client, job["id"])
    assert done["status"] == "completed", done
    assert done["frame_count"] == 10
    assert [item["frame"] for item in done["result"]["frames"]] == job["target_frames"]
    calls_after_first = len(provider.calls)
    assert calls_after_first == 10

    # Near the end of the series, available remaining frames limit the batch.
    job = _start(client, "track_frames", frame="R11.jpg", frame_count=99)
    assert job["frame_count"] == 1
    assert job["target_frames"] == ["R12.jpg"]
    done = _wait_job(client, job["id"])
    assert done["status"] == "completed", done
    assert [item["frame"] for item in done["result"]["frames"]] == ["R12.jpg"]
    assert len(provider.calls) == calls_after_first + 1

    # Lower bound clamp: 0 becomes 1, still limited to available frames.
    job = _start(client, "track_frames", frame="R02.jpg", frame_count=0)
    assert job["frame_count"] == 1
    assert job["target_frames"] == ["R03.jpg"]
    done = _wait_job(client, job["id"])
    assert done["status"] == "completed", done
    assert [item["frame"] for item in done["result"]["frames"]] == ["R03.jpg"]
    assert len(provider.calls) == calls_after_first + 2

    # Negative values also clamp to a single remaining frame.
    job = _start(client, "track_frames", frame="R03.jpg", frame_count=-5)
    assert job["frame_count"] == 1
    assert job["target_frames"] == ["R04.jpg"]
    done = _wait_job(client, job["id"])
    assert done["status"] == "completed", done
    assert [item["frame"] for item in done["result"]["frames"]] == ["R04.jpg"]
    assert len(provider.calls) == calls_after_first + 3
