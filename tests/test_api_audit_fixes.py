"""Regression tests for audit fixes: confirmed protection, queue/QC scopes,
repeat-id validation, history external-change protection and export details.
"""
from __future__ import annotations

import http.client
import io
import json
from pathlib import Path
import threading
from types import SimpleNamespace
from urllib.parse import urlencode
import zipfile

from PIL import Image
import numpy as np
import pytest

from lumbarlabel.api import ApiState, create_server
from lumbarlabel.core.models import Measurement, MissingRecord, Transform
from lumbarlabel.core.session import Session
from lumbarlabel.core.store import SubjectStore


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
        body = None
        headers = {}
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
    array = (110 + 45 * np.sin(xx / 7.0) * np.cos(yy / 5.0)).astype(np.uint8)
    Image.fromarray(array, mode="L").save(path)


def _template(root: Path, vertebra: str, source: str):
    from lumbarlabel.core.models import Template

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


def _measurement(
    vertebra: str,
    angle: float,
    *,
    review_state: str = "confirmed",
    source: str = "human",
) -> Measurement:
    return Measurement(
        vertebra=vertebra,
        contour=[[0, 0], [20, 0], [20, 10], [0, 10]],
        centroid=[10.0, 5.0],
        angle_deg=angle,
        sign=1,
        area_px2=200.0,
        source=source,
        review_state=review_state,
        transform=Transform(10.0, 5.0, lam=1.0, phi_deg=0.0),
    )


@pytest.fixture()
def api(tmp_path: Path, monkeypatch: pytest.MonkeyPatch):
    monkeypatch.delenv("LUMBARLABEL_ALLOW_ANY_PATH", raising=False)
    data_root = tmp_path / "data"
    subject = data_root / "0001"
    high = subject / "high"
    low = subject / "low"
    for name in ("R01.jpg", "R02.jpg"):
        _make_image(high / name)
    for name in ("f0001.jpg", "f0002.jpg", "f0003.jpg"):
        _make_image(low / name)
    _template(subject, "L2", "high/R01.jpg")
    _template(subject, "L3", "high/R01.jpg")

    # Second subject for global review queue.
    subject2 = data_root / "0002"
    _make_image(subject2 / "low" / "g0001.jpg")
    _template(subject2, "L2", "low/g0001.jpg")
    session2 = Session(subject2)
    session2.open_image(subject2 / "low" / "g0001.jpg", 160, 120)
    session2.add_measurement(
        _measurement("L2", 5.0, review_state="draft", source="template")
    )

    session = Session(subject)
    session.open_image(low / "f0001.jpg", 160, 120)
    session.add_measurement(_measurement("L2", 4.0, review_state="draft", source="template"))
    session.add_measurement(_measurement("L3", 8.0, review_state="draft", source="llm"))
    session.open_image(low / "f0002.jpg", 160, 120)
    session.add_measurement(_measurement("L2", 2.0, review_state="confirmed", source="human"))
    session.open_image(low / "f0003.jpg", 160, 120)
    session.add_measurement(_measurement("L2", 11.0, review_state="draft", source="llm"))

    # Repeat R2 on f0001 only: one repeat draft; primary drafts remain separate.
    repeat_session = Session(subject)
    repeat_session.open_repeat(low / "f0001.jpg", "R2", 160, 120)
    repeat_session.add_measurement(
        _measurement("L2", 20.0, review_state="draft", source="llm:repeat")
    )

    state = ApiState(data_root=data_root)
    server = create_server(state, host="127.0.0.1", port=0)
    host, port = server.server_address[:2]
    thread = threading.Thread(target=server.serve_forever, daemon=True)
    thread.start()
    client = Client(host, port)
    try:
        yield SimpleNamespace(
            client=client,
            data_root=data_root,
            subject=subject,
            subject2=subject2,
            state=state,
        )
    finally:
        server.shutdown()
        server.server_close()
        thread.join(timeout=5)


BASE = {"subject": "0001", "series": "low", "frame": "f0001.jpg"}


def _save(client: Client, payload: dict) -> Response:
    return client.post(
        "/api/measurements/save",
        {
            **BASE,
            "vertebra": "L2",
            "transform": {"cx": 80.0, "cy": 60.0, "lam": 0.5, "phi_deg": 0.0},
            **payload,
        },
    )


def test_confirmed_save_requires_explicit_overwrite_for_any_review_state(api):
    client = api.client
    assert _save(client, {"review_state": "confirmed"}).status == 200
    first = client.get("/api/context", BASE).json()["frame_detail"]["vertebrae"]["L2"]
    assert first["review_state"] == "confirmed"

    # Any geometry replacement of a confirmed record needs the explicit flag.
    for state in ("draft", "confirmed"):
        conflict = _save(
            client,
            {
                "review_state": state,
                "transform": {"cx": 90.0, "cy": 65.0, "lam": 0.7, "phi_deg": 3.0},
            },
        )
        assert conflict.status == 409
        assert "confirmed" in conflict.json()["error"]

    # Confirm endpoint only changes review_state, never geometry.
    confirmed = client.post(
        "/api/measurements/confirm",
        {**BASE, "vertebrae": ["L2"]},
    )
    assert confirmed.status == 200
    geometry_after = confirmed.json()["frame"]["vertebrae"]["L2"]
    assert geometry_after["transform"] == first["transform"]
    assert geometry_after["contour"] == first["contour"]

    overwritten = _save(
        client,
        {
            "review_state": "confirmed",
            "overwrite_confirmed": True,
            "transform": {"cx": 90.0, "cy": 65.0, "lam": 0.7, "phi_deg": 3.0},
        },
    )
    assert overwritten.status == 200
    assert overwritten.json()["measurement"]["centroid"][0] == pytest.approx(90.0)


def test_missing_direction_clear_confirmed_protection(api):
    client = api.client
    # Direction-only update targets an existing confirmed measurement.
    assert _save(client, {"review_state": "confirmed"}).status == 200
    direction = {
        **BASE,
        "vertebra": "L2",
        "position": "measured",
        "direction": "missing",
        "reason": "endplate_not_visible",
    }
    assert client.post("/api/missing", direction).status == 409
    ok_direction = client.post(
        "/api/missing", {**direction, "overwrite_confirmed": True}
    )
    assert ok_direction.status == 200
    assert ok_direction.json()["kind"] == "direction_only"
    assert ok_direction.json()["measurement"]["review_state"] == "confirmed"

    # Clear of a confirmed measurement's missing fields.
    assert client.post("/api/missing/clear", {**BASE, "vertebra": "L2"}).status == 409
    cleared = client.post(
        "/api/missing/clear",
        {**BASE, "vertebra": "L2", "overwrite_confirmed": True},
    )
    assert cleared.status == 200
    assert cleared.json()["cleared"] is True

    # Replacing a confirmed measurement by a missing record is protected too.
    replace_missing = {**BASE, "vertebra": "L2", "position": "missing", "direction": "missing"}
    assert client.post("/api/missing", replace_missing).status == 409
    replaced = client.post(
        "/api/missing", {**replace_missing, "overwrite_confirmed": True}
    )
    assert replaced.status == 200
    assert replaced.json()["missing"]["review_state"] == "confirmed"
    assert client.post("/api/missing/clear", {**BASE, "vertebra": "L2"}).status == 409


def test_review_state_must_be_string_not_list_or_dict(api):
    for bad in ([], {}, 123, True):
        response = api.client.post(
            "/api/measurements/save",
            {
                **BASE,
                "vertebra": "L2",
                "transform": {"cx": 80.0, "cy": 60.0, "lam": 0.5, "phi_deg": 0.0},
                "review_state": bad,
            },
        )
        assert response.status == 400
        missing = api.client.post(
            "/api/missing",
            {**BASE, "vertebra": "L3", "review_state": bad},
        )
        assert missing.status == 400


def test_review_queue_global_series_repeat_pagination(api):
    client = api.client
    # Global queue (subject omitted) includes items from both subjects.
    global_res = client.get("/api/review/queue")
    assert global_res.status == 200
    data = global_res.json()
    assert data["subject"] is None
    assert data["offset"] == 0
    assert data["total"] == 4
    assert data["truncated"] is False
    assert {item["subject"] for item in data["items"]} == {"0001", "0002"}
    assert all("subject" in item for item in data["items"])
    assert data["counts"]["all"] == 4

    # Series filter only filters items; counts stay subject/scope wide.
    filtered = client.get("/api/review/queue", {"subject": "0001", "series": "high"}).json()
    assert filtered["items"] == []
    assert filtered["total"] == 0
    assert filtered["counts"] == {
        "all": 0,
        "ai_drafts": 0,
        "manual_drafts": 0,
        "missing_drafts": 0,
        "frames": 0,
    }
    low_only = client.get("/api/review/queue", {"subject": "0001", "series": "low"}).json()
    assert low_only["total"] == 3
    assert low_only["counts"]["all"] == 3
    assert low_only["counts"]["frames"] == 2

    # Pagination with offset/limit and total/truncated.
    page1 = client.get("/api/review/queue", {"subject": "0001", "limit": 2, "offset": 0}).json()
    page2 = client.get("/api/review/queue", {"subject": "0001", "limit": 2, "offset": 2}).json()
    assert page1["total"] == 3 and page1["count"] == 2 and page1["truncated"] is True
    assert page2["total"] == 3 and page2["count"] == 1 and page2["truncated"] is False
    combined = {
        (item["series"], item["frame"], item["vertebra"], item["record_type"])
        for item in page1["items"] + page2["items"]
    }
    assert len(combined) == 3

    # Repeat scope requires subject and only scans repeat drafts, never primary.
    no_subject = client.get("/api/review/queue", {"repeat": "R2"})
    assert no_subject.status == 400
    repeat_queue = client.get(
        "/api/review/queue", {"subject": "0001", "repeat": "R2"}
    ).json()
    assert repeat_queue["total"] == 1
    assert repeat_queue["counts"]["all"] == 1
    item = repeat_queue["items"][0]
    assert item["subject"] == "0001"
    assert item["source"] == "llm:repeat"
    assert item["frame"] == "f0001.jpg"

    # Out-of-range params are explicit 400s.
    assert client.get("/api/review/queue", {"limit": 2001}).status == 400
    assert client.get("/api/review/queue", {"offset": -1}).status == 400
    assert client.get("/api/review/queue", {"limit": 0}).status == 400
    assert client.get("/api/review/queue", {"limit": "abc"}).status == 400


def test_qc_scope_repeat_series_and_pagination(api):
    client = api.client
    # Primary f0001 L2 (4 deg) -> f0003 L2 (11 deg): no large jump.
    # Add a big angle jump in primary to create a primary issue.
    assert _save(
        client,
        {
            "frame": "f0001.jpg",
            "review_state": "confirmed",
            "overwrite_confirmed": True,
            "transform": {"cx": 70.0, "cy": 60.0, "lam": 0.5, "phi_deg": 0.0},
        },
    ).status == 200
    # Primary f0002 has 2 deg; f0003 11 deg -> no issue. Add 60deg on f0003.
    assert _save(
        client,
        {
            "frame": "f0003.jpg",
            "review_state": "confirmed",
            "transform": {"cx": 70.0, "cy": 60.0, "lam": 0.5, "phi_deg": 60.0},
        },
    ).status == 200
    primary = client.get("/api/qc", {"subject": "0001"}).json()
    assert primary["count"] >= 1
    assert primary["total"] == primary["count"]
    assert any(issue["frame"] == "f0003.jpg" for issue in primary["issues"])

    # Series filter keeps only matching series issues.
    high_qc = client.get("/api/qc", {"subject": "0001", "series": "high"}).json()
    assert high_qc["count"] == 0

    # Repeat QC scans only repeat annotations; primary angle jump must not leak.
    # Give repeat R2 an own angle jump on f0003 (repeat file exists only f0001).
    repeat_session = Session(api.subject)
    repeat_session.open_repeat(api.subject / "low" / "f0003.jpg", "R2", 160, 120)
    repeat_session.add_measurement(_measurement("L2", 80.0, review_state="draft", source="llm"))
    repeat_session.open_repeat(api.subject / "low" / "f0002.jpg", "R2", 160, 120)
    repeat_session.add_measurement(_measurement("L2", 80.0, review_state="draft", source="llm"))
    repeat_qc = client.get(
        "/api/qc", {"subject": "0001", "repeat": "R2"}
    ).json()
    assert repeat_qc["count"] >= 1
    assert any(
        issue["frame"] == "f0002.jpg" and issue["kind"] == "angle_jump"
        for issue in repeat_qc["issues"]
    )
    assert not any(
        issue["frame"] == "f0003.jpg" and issue["kind"] == "angle_jump"
        for issue in repeat_qc["issues"]
    )

    # Truncation metadata and limit bounds.
    limited = client.get("/api/qc", {"subject": "0001", "limit": 1}).json()
    assert limited["total"] == primary["count"]
    assert len(limited["issues"]) == 1
    assert limited["truncated"] == (primary["count"] > 1)
    assert client.get("/api/qc", {"subject": "0001", "limit": 5001}).status == 400
    assert client.get("/api/qc", {"subject": "0001", "repeat": "R[2]"}).status == 400


def test_repeat_id_validation_and_list_repeats_literal_matching(api):
    client = api.client
    invalid_ids = ["R[2]", "a/b", "a b", "x" * 65, "R2\x00", "R?2"]
    for rid in invalid_ids:
        assert _save(client, {"repeat": rid}).status == 400
        assert client.get("/api/repeats/delete", {"subject": "0001", "repeat": rid}).status == 404
        res = client.post("/api/repeats/delete", {"subject": "0001", "repeat": rid})
        assert res.status == 400
        frames = client.get(
            "/api/frames",
            {"subject": "0001", "series": "low", "repeat": rid},
        )
        assert frames.status == 400

    # Valid ids remain usable and adjacent cleaned-looking names do not collide.
    assert _save(client, {"repeat": "R2_A"}).status == 200
    assert _save(client, {"repeat": "R2-A"}).status == 200
    store = Session(api.subject).store
    image = api.subject / "low" / "f0001.jpg"
    assert {"R2", "R2_A", "R2-A"} <= set(store.list_repeats(image))

    # A legacy/illegal file with glob metacharacters is ignored rather than
    # exposing an id that no API operation can enter/delete.
    decoy = store.repeat_path(image, "R2")
    decoy.with_name(decoy.name.replace("R2.json", "R[2].json")).write_text("{}", encoding="utf-8")
    ids = store.list_repeats(image)
    assert "R[2]" not in ids
    assert "R2" in ids


def test_history_undo_redo_external_change_returns_409_and_keeps_history(api):
    client = api.client
    saved = _save(client, {"review_state": "draft"})
    assert saved.status == 200
    history = client.get("/api/history", {"subject": "0001"}).json()
    assert history["can_undo"] is True

    # External modification (e.g. MCP/direct file write) after the snapshot.
    session = Session(api.subject)
    session.open_image(api.subject / "low" / "f0001.jpg", 160, 120)
    session.add_measurement(_measurement("L3", 33.0, review_state="draft", source="llm"))
    assert session.frame.vertebrae["L3"].angle_deg == pytest.approx(33.0)

    undo = client.post("/api/history/undo", {"subject": "0001"})
    assert undo.status == 409
    assert "外部修改" in undo.json()["error"]
    still = client.get("/api/history", {"subject": "0001"}).json()
    assert still["can_undo"] is True
    assert still["redo_count"] == 0

    # Restore exact history "after" file content, then undo/redo must still work
    # and also reject an external change before redo.
    # Recreate a clean single-step history for deterministic after snapshot.
    state_history = api.state.history_for(api.subject)
    with api.state._history_lock:
        state_history.undo.clear()
        state_history.redo.clear()
    assert _save(
        client,
        {
            "frame": "f0002.jpg",
            "review_state": "draft",
            "overwrite_confirmed": True,
            "transform": {"cx": 80.0, "cy": 60.0, "lam": 0.5, "phi_deg": 0.0},
        },
    ).status == 200
    assert client.post("/api/history/undo", {"subject": "0001"}).status == 200
    # Now redo expects the "before" file to be unchanged; modify externally.
    frame_file = (
        api.subject / ".anno" / "frames" / "low__f0002.json"
    )
    external = Session(api.subject)
    external.open_image(api.subject / "low" / "f0002.jpg", 160, 120)
    external.add_measurement(_measurement("L3", 44.0, review_state="draft", source="llm"))
    redo = client.post("/api/history/redo", {"subject": "0001"})
    assert redo.status == 409
    history_after = client.get("/api/history", {"subject": "0001"}).json()
    assert history_after["can_redo"] is True
    assert frame_file.exists()


def test_export_all_zip_summary_labelme_relative_path_and_frame_index_fallback(api, tmp_path: Path):
    client = api.client
    # Annotate a high-dose frame with non f_<digits> name R01.jpg.
    assert client.post(
        "/api/measurements/save",
        {
            "subject": "0001",
            "series": "high",
            "frame": "R01.jpg",
            "vertebra": "L2",
            "transform": {"cx": 60.0, "cy": 60.0, "lam": 0.5, "phi_deg": 0.0},
            "review_state": "confirmed",
        },
    ).status == 200
    response = client.get("/api/export", {"subject": "0001", "format": "all"})
    assert response.status == 200
    archive = zipfile.ZipFile(io.BytesIO(response.body))
    names = set(archive.namelist())
    assert "summary.json" in names
    summary = json.loads(archive.read("summary.json").decode("utf-8"))
    assert summary["subject"] == "0001"
    assert summary["frames"]["total"] == 5
    assert summary["frames"]["annotated"] >= 1
    assert summary["measurements"]["total"] >= 1
    assert "branches" in summary and "total" in summary["branches"]

    labelme = json.loads(
        archive.read("labelme/high/R01.json").decode("utf-8")
    )
    assert labelme["imagePath"] == "high/R01.jpg"

    csv_text = archive.read("annotations.csv").decode("utf-8-sig")
    row = next(
        line for line in csv_text.splitlines() if line.startswith("0001,high,R01.jpg")
    )
    columns = csv_text.splitlines()[0].split(",")
    values = row.split(",")
    record = dict(zip(columns, values))
    # R01 has no f_<digits> suffix; fallback is the 1-based series frame index.
    assert record["frame_index"] == "1"


def test_repeats_endpoint_lists_subject_wide_repeat_ids_across_frames(api):
    client = api.client
    # R2 exists only on low/f0001.jpg in the fixture.
    on_empty_frame = client.get(
        "/api/repeats",
        {"subject": "0001", "series": "low", "frame": "f0002.jpg"},
    )
    assert on_empty_frame.status == 200
    assert on_empty_frame.json()["repeat_ids"] == ["R2"]
    ctx_empty = client.get(
        "/api/context",
        {"subject": "0001", "series": "low", "frame": "f0002.jpg"},
    )
    assert ctx_empty.status == 200
    assert ctx_empty.json()["repeat_ids"] == ["R2"]

    on_other_series = client.get(
        "/api/repeats",
        {"subject": "0001", "series": "high", "frame": "R02.jpg"},
    )
    assert on_other_series.status == 200
    assert on_other_series.json()["repeat_ids"] == ["R2"]

    other_subject = client.get(
        "/api/repeats",
        {"subject": "0002", "series": "low", "frame": "g0001.jpg"},
    )
    assert other_subject.status == 200
    assert other_subject.json()["repeat_ids"] == []


def test_confirm_backfills_edge_score_and_repeat_compare_allows_empty_frame(api, tmp_path: Path):
    client = api.client
    # Batch apply creates a draft without geometry-derived edge score.
    save = client.post(
        "/api/measurements/save",
        {
            "subject": "0001",
            "series": "high",
            "frame": "R01.jpg",
            "vertebra": "L2",
            "transform": {"cx": 40.0, "cy": 40.0, "lam": 0.5, "phi_deg": 0.0},
            "review_state": "confirmed",
        },
    )
    assert save.status == 200
    batch = client.post(
        "/api/measurements/batch_apply",
        {
            "subject": "0001",
            "series": "high",
            "frame": "R01.jpg",
            "vertebra": "L2",
            "count": 1,
        },
    )
    assert batch.status == 200
    draft_ctx = client.get(
        "/api/context",
        {"subject": "0001", "series": "high", "frame": "R02.jpg"},
    ).json()
    assert draft_ctx["frame_detail"]["vertebrae"]["L2"]["review_state"] == "draft"
    confirm = client.post(
        "/api/measurements/confirm",
        {
            "subject": "0001",
            "series": "high",
            "frame": "R02.jpg",
            "vertebrae": ["L2"],
        },
    )
    assert confirm.status == 200
    confirmed = confirm.json()["frame"]["vertebrae"]["L2"]
    assert confirmed["review_state"] == "confirmed"
    assert confirmed["edge_score"] is not None
    assert 0.0 <= confirmed["edge_score"] <= 1.0

    # R2 exists only on f0001; comparing on f0002 treats it as an empty copy.
    compare = client.get(
        "/api/repeats/compare",
        {
            "subject": "0001",
            "series": "low",
            "frame": "f0002.jpg",
            "repeat": "R2",
        },
    )
    assert compare.status == 200
    data = compare.json()
    assert data["summary"]["n"] == 0
    assert data["summary"]["missing_in_repeat"] >= 1
