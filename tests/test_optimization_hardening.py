"""Regression tests for safety/UX hardening applied in this round."""
from __future__ import annotations

import http.client
import json
from pathlib import Path
import threading
import time

import numpy as np
from PIL import Image
import pytest

from lumbarlabel.api import ApiState, create_server
from lumbarlabel.api.handlers_review import _review_queue_payload
from lumbarlabel.core import mcp_ops
from lumbarlabel.core.agent.config import (
    AgentConfig,
    load_config,
    redact_secrets,
)
from lumbarlabel.core.agent.jobs import AgentJob
from lumbarlabel.core.agent.manager import AgentManager
from lumbarlabel.core.agent.toolbox import AgentToolbox
from lumbarlabel.core.models import Measurement, Template, Transform
from lumbarlabel.core.session import Session
from lumbarlabel.core.store import SubjectStore


def _image(path: Path) -> None:
    path.parent.mkdir(parents=True, exist_ok=True)
    yy, xx = np.mgrid[0:120, 0:160]
    array = (110 + 45 * np.sin(xx / 7.0) * np.cos(yy / 5.0)).astype(np.uint8)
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


def test_env_base_url_does_not_reuse_saved_file_key(tmp_path, monkeypatch):
    config_dir = tmp_path / "config"
    monkeypatch.setenv("LUMBARLABEL_CONFIG_DIR", str(config_dir))
    monkeypatch.delenv("LUMBARLABEL_AGENT_API_KEY", raising=False)
    monkeypatch.setenv("LUMBARLABEL_AGENT_BASE_URL", "https://provider-b.example/v1")
    config_dir.mkdir(parents=True)
    (config_dir / "agent.json").write_text(
        json.dumps(
            {
                "enabled": True,
                "base_url": "https://provider-a.example/v1",
                "model": "vision",
                "api_key": "file-secret",
            }
        ),
        encoding="utf-8",
    )
    config = load_config()
    assert config.base_url == "https://provider-b.example/v1"
    assert config.api_key == ""
    assert config.api_key_source == "none"

    monkeypatch.setenv("LUMBARLABEL_AGENT_API_KEY", "env-secret")
    config = load_config()
    assert config.api_key == "env-secret"
    assert config.api_key_source == "env"


def test_redaction_keeps_plain_english_bearer_token_message():
    text = redact_secrets(
        "Missing bearer token in header; Authorization: Bearer sk-secret-value",
        "sk-secret-value",
    )
    assert "Missing bearer token in header" in text
    assert "sk-secret-value" not in text


def test_blind_render_does_not_read_or_quarantine_primary_annotation(tmp_path, monkeypatch):
    monkeypatch.setenv("LUMBARLABEL_DATA_ROOT", str(tmp_path))
    root = tmp_path / "S1"
    image = root / "high" / "f1.jpg"
    _image(image)
    corrupt = root / ".anno" / "frames" / "high__f1.json"
    corrupt.parent.mkdir(parents=True, exist_ok=True)
    corrupt.write_text("{broken json", encoding="utf-8")

    output = tmp_path / "blind.png"
    meta = mcp_ops.render_frame(
        "S1",
        "high",
        "f1.jpg",
        show_existing=False,
        grid=False,
        output_path=str(output),
    )
    assert meta["frame_status"] == "hidden"
    assert corrupt.exists(), "blind render must not touch/quarantine primary annotations"
    assert corrupt.read_text(encoding="utf-8") == "{broken json"
    assert not list(corrupt.parent.glob("*.corrupt-*"))


def test_resolve_subject_rejects_data_root_and_nested_directories(tmp_path, monkeypatch):
    monkeypatch.setenv("LUMBARLABEL_DATA_ROOT", str(tmp_path))
    monkeypatch.delenv("LUMBARLABEL_ALLOW_ANY_PATH", raising=False)
    subject = tmp_path / "S1"
    nested = subject / "high"
    nested.mkdir(parents=True)
    _image(nested / "f1.jpg")

    with pytest.raises(ValueError, match="not the data root itself"):
        mcp_ops.resolve_subject(".", str(tmp_path))
    with pytest.raises(ValueError, match="direct child"):
        mcp_ops.resolve_subject("S1/high", str(tmp_path))
    assert mcp_ops.resolve_subject("S1", str(tmp_path)) == subject.resolve()


def test_store_does_not_silently_fallback_outside_object(tmp_path, monkeypatch):
    external = tmp_path / "external"
    monkeypatch.setenv("LOCALAPPDATA", str(external))
    subject = tmp_path / "S1"
    (subject / "high").mkdir(parents=True)
    _image(subject / "high" / "f1.jpg")
    (subject / ".anno").write_text("not a directory", encoding="utf-8")
    with pytest.raises(OSError, match="标注目录"):
        SubjectStore(subject)
    assert not external.exists()


def test_list_subject_repeats_matches_and_is_fast_with_many_frames(tmp_path):
    subject = tmp_path / "S1"
    images = []
    for index in range(1, 121):
        image = subject / "low" / f"f{index:04d}.jpg"
        _image(image)
        images.append(image)
    store = SubjectStore(subject)
    for idx, image in enumerate(images[:100]):
        store.save_repeat(image, "R2" if idx % 2 else "R1", Session(subject).open_image(image, 160, 120))
    # Repeat ids may contain double underscores; ensure prefix matching stays exact.
    store.save_repeat(images[0], "R__odd", Session(subject).open_image(images[0], 160, 120))
    started = time.monotonic()
    ids = store.list_subject_repeats()
    elapsed = time.monotonic() - started
    assert set(ids) == {"R1", "R2", "R__odd"}
    assert elapsed < 1.0


def test_review_queue_kind_filter_applies_before_pagination(tmp_path, monkeypatch):
    monkeypatch.setenv("LUMBARLABEL_CONFIG_DIR", str(tmp_path / "config"))
    root = tmp_path / "data"
    subject = root / "0001"
    _image(subject / "high" / "f1.jpg")
    session = Session(subject)
    session.open_image(subject / "high" / "f1.jpg", 160, 120)
    template = Template.build(
        "L1", [[20, 20], [70, 20], [70, 80], [20, 80]], [0, 1], "high/f1.jpg", sign=1
    )
    for level, state, source in (
        ("L1", "draft", "human"),
        ("L2", "draft", "human"),
        ("L3", "draft", "llm"),
    ):
        measurement = Measurement.from_template(
            template, Transform(cx=60, cy=50, lam=0.8, phi_deg=0.0)
        )
        measurement.vertebra = level
        measurement.review_state = state
        measurement.source = source
        session.add_measurement(measurement)
    state = ApiState(data_root=root)
    payload = _review_queue_payload(
        state, {"subject": ["0001"], "kind": ["ai"], "limit": ["1"]}
    )
    assert payload["counts"]["all"] == 3
    assert payload["counts"]["ai_drafts"] == 1
    assert payload["total"] == 1
    assert len(payload["items"]) == 1
    assert payload["items"][0]["vertebra"] == "L3"
    assert payload["items"][0]["ai"] is True


def test_post_rejects_non_json_and_cross_origin(tmp_path, monkeypatch):
    monkeypatch.setenv("LUMBARLABEL_CONFIG_DIR", str(tmp_path / "config"))
    state = ApiState(data_root=tmp_path)
    server = create_server(state, host="127.0.0.1", port=0)
    host, port = server.server_address[:2]
    thread = threading.Thread(target=server.serve_forever, daemon=True)
    thread.start()
    try:
        def post(body: str, headers: dict[str, str]):
            conn = http.client.HTTPConnection(host, port, timeout=5)
            conn.request("POST", "/api/settings/data_root", body=body, headers=headers)
            response = conn.getresponse()
            status = response.status
            response.read()
            conn.close()
            return status

        payload = json.dumps({"data_root": str(tmp_path / "next")})
        assert post(payload, {"Content-Type": "text/plain"}) == 415
        assert (
            post(
                payload,
                {"Content-Type": "application/json", "Origin": "http://evil.example"},
            )
            == 403
        )
        assert post(payload, {"Content-Type": "application/json"}) == 200
    finally:
        server.shutdown()
        server.server_close()
        thread.join(timeout=5)


def test_agent_toolbox_stays_bound_to_job_root_after_root_switch(tmp_path):
    root_a = tmp_path / "A"
    root_b = tmp_path / "B"
    for root in (root_a, root_b):
        subject = root / "S1"
        _image(subject / "high" / "f1.jpg")
        _template(subject, "L1", "high/f1.jpg")
    manager = AgentManager(data_root=root_b)
    job = AgentJob(
        id="job-root",
        subject="S1",
        series="high",
        frame="f1.jpg",
        repeat=None,
        task="annotate_frame",
        vertebra=None,
        created_at=time.time(),
        max_steps=4,
        subject_root=root_a / "S1",
    )
    config = AgentConfig(enabled=True, base_url="http://127.0.0.1:9/v1", model="m")
    toolbox = AgentToolbox(
        manager=manager,
        job=job,
        config=config,
        workdir=tmp_path / "work",
    )
    result, _images = toolbox.execute(
        "save_draft",
        {
            "vertebra": "L1",
            "cx": 70,
            "cy": 50,
            "lam": 0.8,
            "phi_deg": 0.0,
            "template_version": 1,
        },
    )
    assert toolbox.drafts and toolbox.drafts[0]["vertebra"] == "L1"
    assert (root_a / "S1" / ".anno" / "frames" / "high__f1.json").exists()
    assert not (root_b / "S1" / ".anno" / "frames" / "high__f1.json").exists()
    manager.shutdown()
