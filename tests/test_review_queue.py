"""Review queue API tests using only temporary synthetic subject data."""
from __future__ import annotations

import http.client
import json
from pathlib import Path
import threading
from types import SimpleNamespace
from urllib.parse import urlencode

import pytest

from lumbarlabel.api import ApiState, create_server
from lumbarlabel.core.models import Measurement, MissingRecord, Transform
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

    def request(self, method: str, path: str) -> Response:
        conn = http.client.HTTPConnection(self.host, self.port, timeout=20)
        try:
            conn.request(method, path)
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
            path = f"{path}?{urlencode(query)}"
        return self.request("GET", path)


def _measurement(
    vertebra: str,
    angle_deg: float,
    *,
    review_state: str = "confirmed",
    source: str = "template",
    centroid: tuple[float, float] = (10.0, 5.0),
    edge_score: float | None = None,
    template_version: int = 1,
    template_source: str = "",
    transform: Transform | None = None,
) -> Measurement:
    return Measurement(
        vertebra=vertebra,
        contour=[[0.0, 0.0], [20.0, 0.0], [20.0, 10.0], [0.0, 10.0]],
        centroid=[centroid[0], centroid[1]],
        angle_deg=angle_deg,
        sign=1,
        area_px2=200.0,
        source=source,
        template_version=template_version,
        template_source=template_source,
        transform=transform,
        review_state=review_state,
        edge_score=edge_score,
    )


def _missing(
    vertebra: str,
    *,
    reason: str = "occluded",
    note: str = "",
    review_state: str = "confirmed",
    source: str = "human",
) -> MissingRecord:
    return MissingRecord(
        vertebra=vertebra,
        reason=reason,
        note=note,
        review_state=review_state,
        source=source,
    )


def _annotate(
    session: Session,
    image: Path,
    *,
    measurements: tuple[Measurement, ...] = (),
    missing: tuple[MissingRecord, ...] = (),
) -> None:
    session.open_image(image, 160, 120)
    for item in measurements:
        session.add_measurement(item)
    for record in missing:
        session.mark_missing(record)


def _build_review_subject(data_root: Path) -> Path:
    """Create synthetic subject 0100 with mixed confirmed/draft annotations.

    Folder names deliberately sort opposite to scan_subject series order
    (high_dose before low_dose), and frame names use numeric suffixes where
    natural order (f2 before f10) differs from lexical order.
    """
    root = data_root / "0100"
    high = root / "z_high_dose"
    low = root / "a_low_dose"
    high.mkdir(parents=True)
    low.mkdir(parents=True)

    for name in ("h2.jpg", "h10.jpg"):
        (high / name).write_bytes(b"synthetic-high-dose")
    for name in ("f2.jpg", "f10.jpg"):
        (low / name).write_bytes(b"synthetic-low-dose")

    session = Session(root)

    # High-dose h10: confirmed records only, so the whole frame must be absent.
    _annotate(
        session,
        high / "h10.jpg",
        measurements=(_measurement("L1", 3.0, review_state="confirmed"),),
        missing=(_missing("L4", reason="out_of_view", review_state="confirmed"),),
    )

    # High-dose h2: one manual draft, one AI draft, one confirmed measurement.
    _annotate(
        session,
        high / "h2.jpg",
        measurements=(
            _measurement("L2", 4.0, review_state="draft", source="template"),
            _measurement(
                "L3",
                8.0,
                review_state="draft",
                source="llm",
                centroid=(30.0, 40.0),
                transform=Transform(30.0, 40.0, lam=0.95, phi_deg=2.0),
            ),
            _measurement("S1", 0.0, review_state="confirmed"),
        ),
    )

    # Low-dose f2: confirmed measurement + confirmed missing excluded; manual
    # measurement draft, AI measurement draft, and AI missing draft included.
    _annotate(
        session,
        low / "f2.jpg",
        measurements=(
            _measurement("L1", 1.0, review_state="confirmed"),
            _measurement(
                "L3",
                12.5,
                review_state="draft",
                source="manual",
                centroid=(21.5, 33.25),
                edge_score=0.876543,
                template_version=4,
                template_source="D01.jpg",
                transform=Transform(21.5, 33.25, lam=1.25, phi_deg=3.5),
            ),
            _measurement(
                "S1",
                -7.25,
                review_state="draft",
                source="llm",
                centroid=(40.0, 50.0),
                transform=Transform(40.0, 50.0, lam=1.0, phi_deg=0.0),
            ),
        ),
        missing=(
            _missing("L4", reason="fracture", review_state="confirmed"),
            _missing(
                "L2",
                reason="occluded",
                note="synthetic overlap near L3",
                review_state="draft",
                source="llm",
            ),
        ),
    )

    # Low-dose f10: AI draft with a source variant that still starts with llm.
    _annotate(
        session,
        low / "f10.jpg",
        measurements=(
            _measurement("L2", 2.0, review_state="confirmed"),
            _measurement(
                "L5",
                15.0,
                review_state="draft",
                source="llm:auto",
                centroid=(50.0, 60.0),
                transform=Transform(50.0, 60.0, lam=1.1, phi_deg=-1.0),
            ),
        ),
    )
    return root


def _build_confirmed_only_subject(data_root: Path) -> Path:
    root = data_root / "0200"
    high = root / "high_dose"
    high.mkdir(parents=True)
    (high / "f1.jpg").write_bytes(b"synthetic-confirmed-only")
    _annotate(
        Session(root),
        high / "f1.jpg",
        measurements=(_measurement("L1", 5.0, review_state="confirmed"),),
        missing=(_missing("L2", reason="occluded", review_state="confirmed"),),
    )
    return root


@pytest.fixture()
def api(tmp_path: Path, monkeypatch: pytest.MonkeyPatch):
    monkeypatch.delenv("LUMBARLABEL_ALLOW_ANY_PATH", raising=False)
    data_root = tmp_path / "data"
    _build_review_subject(data_root)
    _build_confirmed_only_subject(data_root)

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
            tmp_path=tmp_path,
        )
    finally:
        server.shutdown()
        server.server_close()
        thread.join(timeout=5)


EXPECTED_KEYS = [
    ("z_high_dose", "h2.jpg", "L2", "measurement"),
    ("z_high_dose", "h2.jpg", "L3", "measurement"),
    ("a_low_dose", "f2.jpg", "L2", "missing"),
    ("a_low_dose", "f2.jpg", "L3", "measurement"),
    ("a_low_dose", "f2.jpg", "S1", "measurement"),
    ("a_low_dose", "f10.jpg", "L5", "measurement"),
]

EXPECTED_COUNTS = {
    "all": 6,
    "ai_drafts": 4,
    "manual_drafts": 2,
    "missing_drafts": 1,
    "frames": 3,
}


def test_review_queue_items_order_counts_and_fields(api):
    response = api.client.get("/api/review/queue", {"subject": "0100"})
    assert response.status == 200
    assert response.content_type.startswith("application/json")
    data = response.json()

    assert data["subject"] == "0100"
    assert data["count"] == 6
    assert data["offset"] == 0
    assert data["total"] == 6
    assert data["truncated"] is False
    assert data["counts"] == EXPECTED_COUNTS
    items = data["items"]
    assert len(items) == 6
    assert [
        (item["series"], item["frame"], item["vertebra"], item["record_type"])
        for item in items
    ] == EXPECTED_KEYS

    # Every returned item is a draft; nothing on the confirmed-only h10 frame
    # or any confirmed record leaks into the queue.
    assert all(item["review_state"] == "draft" for item in items)
    assert all(item["frame"] != "h10.jpg" for item in items)
    returned = {(i["series"], i["frame"], i["vertebra"], i["record_type"]) for i in items}
    assert ("a_low_dose", "f2.jpg", "L1", "measurement") not in returned
    assert ("a_low_dose", "f2.jpg", "L4", "missing") not in returned
    assert ("z_high_dose", "h2.jpg", "S1", "measurement") not in returned

    measurement_keys = {
        "subject",
        "record_type",
        "series",
        "frame",
        "vertebra",
        "source",
        "ai",
        "review_state",
        "angle_deg",
        "lam",
        "centroid",
        "edge_score",
        "template_version",
        "template_source",
    }
    missing_keys = {
        "subject",
        "record_type",
        "series",
        "frame",
        "vertebra",
        "source",
        "ai",
        "review_state",
        "missing_reason",
        "note",
    }

    high_manual = items[0]
    assert set(high_manual) == measurement_keys
    assert high_manual == {
        "subject": "0100",
        "record_type": "measurement",
        "series": "z_high_dose",
        "frame": "h2.jpg",
        "vertebra": "L2",
        "source": "template",
        "ai": False,
        "review_state": "draft",
        "angle_deg": 4.0,
        "lam": 1.0,
        "centroid": [10.0, 5.0],
        "edge_score": None,
        "template_version": 1,
        "template_source": "",
    }

    high_ai = items[1]
    assert set(high_ai) == measurement_keys
    assert high_ai["source"] == "llm"
    assert high_ai["ai"] is True
    assert high_ai["review_state"] == "draft"
    assert high_ai["angle_deg"] == 8.0
    assert high_ai["lam"] == 0.95
    assert high_ai["centroid"] == [30.0, 40.0]
    assert high_ai["edge_score"] is None
    assert high_ai["template_version"] == 1
    assert high_ai["template_source"] == ""

    missing_ai = items[2]
    assert set(missing_ai) == missing_keys
    assert missing_ai == {
        "subject": "0100",
        "record_type": "missing",
        "series": "a_low_dose",
        "frame": "f2.jpg",
        "vertebra": "L2",
        "source": "llm",
        "ai": True,
        "review_state": "draft",
        "missing_reason": "occluded",
        "note": "synthetic overlap near L3",
    }

    low_manual = items[3]
    assert set(low_manual) == measurement_keys
    assert low_manual == {
        "subject": "0100",
        "record_type": "measurement",
        "series": "a_low_dose",
        "frame": "f2.jpg",
        "vertebra": "L3",
        "source": "manual",
        "ai": False,
        "review_state": "draft",
        "angle_deg": 12.5,
        "lam": 1.25,
        "centroid": [21.5, 33.25],
        "edge_score": 0.876543,
        "template_version": 4,
        "template_source": "D01.jpg",
    }

    low_s1 = items[4]
    assert set(low_s1) == measurement_keys
    assert low_s1["source"] == "llm"
    assert low_s1["ai"] is True
    assert low_s1["angle_deg"] == -7.25
    assert low_s1["lam"] == 1.0
    assert low_s1["centroid"] == [40.0, 50.0]

    low_l5 = items[5]
    assert set(low_l5) == measurement_keys
    assert low_l5["source"] == "llm:auto"
    assert low_l5["ai"] is True
    assert low_l5["angle_deg"] == 15.0
    assert low_l5["lam"] == pytest.approx(1.1)
    assert low_l5["centroid"] == [50.0, 60.0]


def test_review_queue_limit_truncation_and_defaults(api):
    default = api.client.get("/api/review/queue", {"subject": "0100"})
    assert default.status == 200
    default_data = default.json()
    assert default_data["count"] == 6
    assert len(default_data["items"]) == 6
    assert default_data["truncated"] is False
    assert default_data["counts"] == EXPECTED_COUNTS

    larger = api.client.get(
        "/api/review/queue", {"subject": "0100", "limit": 100}
    )
    assert larger.status == 200
    larger_data = larger.json()
    assert larger_data["count"] == 6
    assert len(larger_data["items"]) == 6
    assert larger_data["truncated"] is False
    assert larger_data["counts"] == EXPECTED_COUNTS

    limited = api.client.get(
        "/api/review/queue", {"subject": "0100", "limit": 1}
    )
    assert limited.status == 200
    limited_data = limited.json()
    assert limited_data["count"] == 1
    assert len(limited_data["items"]) == 1
    assert limited_data["truncated"] is True
    # counts always describe the full subject, not just the returned page.
    assert limited_data["counts"] == EXPECTED_COUNTS
    assert limited_data["items"][0] == default_data["items"][0]

    middle = api.client.get(
        "/api/review/queue", {"subject": "0100", "limit": 4}
    )
    assert middle.status == 200
    middle_data = middle.json()
    assert middle_data["count"] == 4
    assert len(middle_data["items"]) == 4
    assert middle_data["truncated"] is True
    assert middle_data["counts"] == EXPECTED_COUNTS

    exact = api.client.get(
        "/api/review/queue", {"subject": "0100", "limit": 6}
    )
    assert exact.status == 200
    exact_data = exact.json()
    assert exact_data["count"] == 6
    assert len(exact_data["items"]) == 6
    assert exact_data["truncated"] is False


@pytest.mark.parametrize("limit", ["0", "abc"])
def test_review_queue_rejects_invalid_limit(api, limit: str):
    response = api.client.get(
        "/api/review/queue", {"subject": "0100", "limit": limit}
    )
    assert response.status == 400
    body = response.json()
    assert "limit" in body["error"]


def test_review_queue_subject_without_drafts_returns_empty(api):
    response = api.client.get("/api/review/queue", {"subject": "0200"})
    assert response.status == 200
    data = response.json()
    assert data == {
        "subject": "0200",
        "count": 0,
        "offset": 0,
        "total": 0,
        "truncated": False,
        "counts": {
            "all": 0,
            "ai_drafts": 0,
            "manual_drafts": 0,
            "missing_drafts": 0,
            "frames": 0,
        },
        "items": [],
    }
