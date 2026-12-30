"""Tests for agent retry flow and real provider cancellation."""
from __future__ import annotations

import http.client
import json
from pathlib import Path
import select
import socket
import threading
import time
from types import SimpleNamespace

import numpy as np
from PIL import Image
import pytest

from lumbarlabel.api import ApiState
from lumbarlabel.api.common import ApiError
from lumbarlabel.api.handlers_agent import (
    _agent_config_update_payload,
    _agent_job_cancel_payload,
    _agent_job_create_payload,
    _agent_job_retry_payload,
)
from lumbarlabel.core.agent import (
    AgentConfig,
    OpenAICompatibleProvider,
    ProviderError,
)
from lumbarlabel.core.models import Template
from lumbarlabel.core.session import Session


def _make_image(path: Path) -> None:
    path.parent.mkdir(parents=True, exist_ok=True)
    yy, xx = np.mgrid[0:120, 0:160]
    array = (110 + 40 * np.sin(xx / 7.0) * np.cos(yy / 5.0)).astype(
        np.uint8
    )
    Image.fromarray(array, mode="L").save(path)


def _save_template(root: Path, vertebra: str, source: str) -> Template:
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


class ScriptedProvider:
    def __init__(self, turns: list[object]) -> None:
        self.turns = list(turns)
        self.calls: list[list[dict]] = []

    def chat(self, messages, tools, *, timeout=90):
        self.calls.append(json.loads(json.dumps(messages, ensure_ascii=False)))
        action = self.turns.pop(0) if self.turns else _final("已完成")
        if isinstance(action, BaseException):
            raise action
        usage = {"prompt_tokens": 10, "completion_tokens": 5, "total_tokens": 15}
        return action, usage


class GatedProvider:
    def __init__(self, gate: threading.Event, entered: threading.Event) -> None:
        self.gate = gate
        self.entered = entered
        self.calls = 0

    def chat(self, messages, tools, *, timeout=90):
        self.calls += 1
        self.entered.set()
        self.gate.wait(timeout=5)
        return _final("完成"), {
            "prompt_tokens": 1,
            "completion_tokens": 1,
            "total_tokens": 2,
        }


def _wait_terminal(manager, job_id: str, timeout: float = 6.0) -> dict:
    deadline = time.time() + timeout
    while time.time() < deadline:
        job = manager.get_job(job_id)
        if job is not None and job["status"] not in {"queued", "running"}:
            return job
        time.sleep(0.02)
    raise AssertionError(f"job did not finish: {manager.get_job(job_id)}")


@pytest.fixture()
def agent_env(tmp_path: Path, monkeypatch: pytest.MonkeyPatch):
    monkeypatch.setenv("LUMBARLABEL_CONFIG_DIR", str(tmp_path / "config"))
    for key in (
        "LUMBARLABEL_AGENT_API_KEY",
        "LUMBARLABEL_AGENT_ENABLED",
        "LUMBARLABEL_AGENT_BASE_URL",
        "LUMBARLABEL_AGENT_MODEL",
    ):
        monkeypatch.delenv(key, raising=False)
    data_root = tmp_path / "data"
    subject = data_root / "0001"
    series = subject / "高剂量X线"
    for name in ("R01.jpg", "R02.jpg", "R03.jpg", "R04.jpg"):
        _make_image(series / name)
    _save_template(subject, "L1", "高剂量X线/R01.jpg")
    state = ApiState(data_root=data_root)
    try:
        yield SimpleNamespace(
            state=state,
            data_root=data_root,
            subject=subject,
            series=series,
            tmp_path=tmp_path,
        )
    finally:
        state.agent_manager.shutdown()


def _configure(env, *, enabled: bool = True) -> None:
    _agent_config_update_payload(
        env.state,
        {
            "enabled": enabled,
            "base_url": "http://127.0.0.1:9/v1",
            "model": "fake-vision",
            "api_key": "test-secret",
            "max_steps": 6,
        },
    )


def _start_review(env) -> dict:
    return _agent_job_create_payload(
        env.state,
        {
            "subject": "0001",
            "series": "高剂量X线",
            "frame": "R01.jpg",
            "task": "review",
        },
    )


def test_retry_failed_and_cancelled_jobs_sets_retry_of(agent_env):
    state = agent_env.state
    manager = state.agent_manager
    _configure(agent_env)

    failing = ScriptedProvider([ProviderError("模型服务认证失败")])
    manager.provider_factory = lambda _cfg: failing
    job = _start_review(agent_env)
    failed = _wait_terminal(manager, job["id"])
    assert failed["status"] == "failed"
    assert failed["retry_of"] is None

    retry_provider = ScriptedProvider([_final("重试完成")])
    manager.provider_factory = lambda _cfg: retry_provider
    retried = _agent_job_retry_payload(state, job["id"])
    assert retried["id"] != job["id"]
    assert retried["retry_of"] == job["id"]
    assert retried["task"] == "review"
    assert retried["subject"] == "0001"
    finished = _wait_terminal(manager, retried["id"])
    assert finished["status"] == "completed"
    assert finished["retry_of"] == job["id"]
    assert finished["result"]["message"] == "重试完成"
    assert manager.get_job(job["id"])["status"] == "failed"

    # Cancelling a running job and retrying produces a fresh cancelled->new job.
    gate = threading.Event()
    entered = threading.Event()
    gated = GatedProvider(gate, entered)
    manager.provider_factory = lambda _cfg: gated
    job2 = _start_review(agent_env)
    assert entered.wait(2.0)
    cancelled = _agent_job_cancel_payload(state, job2["id"])
    assert cancelled["status"] in {"queued", "running", "cancelled"}
    gate.set()
    cancelled_done = _wait_terminal(manager, job2["id"])
    assert cancelled_done["status"] == "cancelled"

    final_provider = ScriptedProvider([_final("取消后重试完成")])
    manager.provider_factory = lambda _cfg: final_provider
    retried2 = _agent_job_retry_payload(state, job2["id"])
    assert retried2["id"] != job2["id"]
    assert retried2["retry_of"] == job2["id"]
    done2 = _wait_terminal(manager, retried2["id"])
    assert done2["status"] == "completed"
    assert done2["result"]["message"] == "取消后重试完成"


def test_retry_rejects_running_missing_and_disabled(agent_env):
    state = agent_env.state
    manager = state.agent_manager
    _configure(agent_env)
    gate = threading.Event()
    entered = threading.Event()
    manager.provider_factory = lambda _cfg: GatedProvider(gate, entered)
    job = _start_review(agent_env)
    assert entered.wait(2.0)
    with pytest.raises(ApiError) as busy:
        _agent_job_retry_payload(state, job["id"])
    assert busy.value.status == 409
    assert "仍在运行" in busy.value.message
    gate.set()
    done = _wait_terminal(manager, job["id"])
    assert done["status"] == "completed"

    with pytest.raises(ApiError) as missing:
        _agent_job_retry_payload(state, "does-not-exist")
    assert missing.value.status == 404
    assert missing.value.message == "agent job not found"

    _configure(agent_env, enabled=False)
    with pytest.raises(ApiError) as disabled:
        _agent_job_retry_payload(state, job["id"])
    assert disabled.value.status == 400
    assert "未启用" in disabled.value.message


def test_retry_track_frames_keeps_requested_count_and_skips_recorded(agent_env):
    state = agent_env.state
    manager = state.agent_manager
    _configure(agent_env)
    first_provider = ScriptedProvider(
        [
            _tool_call(
                "save-r02",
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
            ProviderError("临时失败"),
        ]
    )
    manager.provider_factory = lambda _cfg: first_provider
    job = _agent_job_create_payload(
        state,
        {
            "subject": "0001",
            "series": "高剂量X线",
            "frame": "R01.jpg",
            "task": "track_frames",
            "frame_count": 2,
        },
    )
    assert job["frame_count"] == 2
    assert job["target_frames"] == ["R02.jpg", "R03.jpg"]
    failed = _wait_terminal(manager, job["id"])
    assert failed["status"] == "failed"
    r02_frame = Session(agent_env.subject).store.load_frame(
        agent_env.series / "R02.jpg", 160, 120
    )
    assert r02_frame.vertebrae["L1"].review_state == "draft"
    assert r02_frame.vertebrae["L1"].source == "llm"

    retry_provider = ScriptedProvider([_final("跳过已记录帧")])
    manager.provider_factory = lambda _cfg: retry_provider
    retried = _agent_job_retry_payload(state, job["id"])
    assert retried["retry_of"] == job["id"]
    assert retried["frame_count"] == 2
    assert retried["target_frames"] == ["R02.jpg", "R03.jpg"]
    done = _wait_terminal(manager, retried["id"])
    assert done["status"] == "completed", done
    assert len(retry_provider.calls) == 1
    assert "R03.jpg" in json.dumps(retry_provider.calls[0], ensure_ascii=False)
    frames = done["result"]["frames"]
    assert [item["frame"] for item in frames] == ["R02.jpg", "R03.jpg"]
    assert frames[0]["skipped"] is True
    assert frames[0]["pending"] == []
    assert frames[1]["skipped"] is False
    assert frames[1]["pending"] == ["L1"]
    # The original draft on R02 was not overwritten by the retry.
    after = Session(agent_env.subject).store.load_frame(
        agent_env.series / "R02.jpg", 160, 120
    )
    assert after.vertebrae["L1"].review_state == "draft"


def test_provider_cancel_interrupts_blocked_request_and_closes_connection():
    from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

    arrived = threading.Event()
    connection_closed = threading.Event()
    active_lock = threading.Lock()
    active_requests = [0]

    class BlockingHandler(BaseHTTPRequestHandler):
        protocol_version = "HTTP/1.1"

        def log_message(self, fmt, *args):
            pass

        def do_POST(self):  # noqa: N802
            with active_lock:
                active_requests[0] += 1
            try:
                length = int(self.headers.get("Content-Length", "0"))
                if length:
                    self.rfile.read(length)
                arrived.set()
                deadline = time.time() + 5.0
                self.connection.settimeout(0.2)
                while time.time() < deadline:
                    readable, _w, _x = select.select(
                        [self.connection], [], [], 0.1
                    )
                    if not readable:
                        continue
                    try:
                        chunk = self.connection.recv(1)
                    except OSError:
                        connection_closed.set()
                        break
                    if not chunk:
                        connection_closed.set()
                        break
            finally:
                self.close_connection = True
                with active_lock:
                    active_requests[0] -= 1

    server = ThreadingHTTPServer(("127.0.0.1", 0), BlockingHandler)
    server.daemon_threads = True
    server_thread = threading.Thread(
        target=server.serve_forever, daemon=True
    )
    server_thread.start()
    host, port = server.server_address[:2]
    cancel_event = threading.Event()
    config = AgentConfig(
        enabled=True,
        base_url=f"http://{host}:{port}/v1",
        model="blocked-model",
        api_key="secret-key",
    )
    provider = OpenAICompatibleProvider(config, cancel_event=cancel_event)
    result: dict[str, object] = {}

    def run_provider() -> None:
        try:
            provider.chat(
                [{"role": "user", "content": "hello"}],
                [],
                timeout=10.0,
            )
        except BaseException as exc:  # noqa: BLE001 - asserted below
            result["exc"] = exc
            result["finished_at"] = time.time()

    worker = threading.Thread(target=run_provider, daemon=True)
    try:
        worker.start()
        assert arrived.wait(3.0)
        started = time.time()
        cancel_event.set()
        worker.join(timeout=2.0)
        assert not worker.is_alive()
        exc = result.get("exc")
        assert isinstance(exc, ProviderError), result
        assert str(exc) == "已取消"
        assert time.time() - started < 1.5
        assert connection_closed.wait(2.0)
        deadline = time.time() + 2.0
        while time.time() < deadline:
            with active_lock:
                active = active_requests[0]
            if active == 0:
                break
            time.sleep(0.02)
        assert active == 0
        deadline = time.time() + 1.0
        while time.time() < deadline:
            if not any(
                thread.name == "lumbarlabel-agent-cancel"
                and thread.is_alive()
                for thread in threading.enumerate()
            ):
                break
            time.sleep(0.02)
        assert not any(
            thread.name == "lumbarlabel-agent-cancel"
            and thread.is_alive()
            for thread in threading.enumerate()
        )
    finally:
        cancel_event.set()
        server.shutdown()
        server.server_close()
        server_thread.join(timeout=5)


@pytest.mark.parametrize(
    ("error", "expected_fragment"),
    [
        (ConnectionRefusedError(10061, "refused"), "拒绝连接"),
        (OSError(111, "Connection refused"), "拒绝连接"),
        (TimeoutError("timed out"), "超时"),
        (socket.timeout("timed out"), "超时"),
        (socket.gaierror(-2, "Name or service not known"), "无法解析地址"),
        (OSError(13, "Permission denied [WinError 5]"), "无法连接到"),
        (http.client.HTTPException("bad status sk-secret"), "无法连接到"),
    ],
)
def test_provider_connection_errors_are_localized(
    monkeypatch: pytest.MonkeyPatch, error: BaseException, expected_fragment: str
):
    from lumbarlabel.core.agent import provider as provider_module

    def fail(*args, **kwargs):
        raise error

    monkeypatch.setattr(provider_module, "_request_raw", fail)
    url = "http://127.0.0.1:8765/v1/chat/completions"
    with pytest.raises(ProviderError) as caught:
        provider_module._http_json(url, payload={}, api_key="sk-secret")
    text = str(caught.value)
    assert text.startswith("无法连接模型服务")
    assert "127.0.0.1:8765" in text
    assert expected_fragment in text
    assert "[Errno" not in text
    assert "[WinError" not in text
    assert "sk-secret" not in text


def test_provider_connection_error_preserves_cancel_semantics(monkeypatch):
    from lumbarlabel.core.agent import provider as provider_module

    cancel_event = threading.Event()
    cancel_event.set()

    def fail(*args, **kwargs):
        raise OSError(111, "Connection refused")

    monkeypatch.setattr(provider_module, "_request_raw", fail)
    with pytest.raises(ProviderError) as caught:
        provider_module._http_json(
            "http://127.0.0.1:8765/v1/chat/completions",
            payload={},
            api_key="sk-secret",
            cancel_event=cancel_event,
        )
    assert str(caught.value) == "已取消"
