from pathlib import Path

import pytest

from lumbarlabel.core.models import Measurement
from lumbarlabel.core.repeatability import aggregate_repeatability, compare_frames
from lumbarlabel.core.session import Session


@pytest.fixture()
def subject(tmp_path: Path) -> Path:
    root = tmp_path / "D01"
    (root / "low_dose").mkdir(parents=True)
    (root / "high_dose").mkdir(parents=True)
    (root / "high_dose" / "D01-R01.jpg").write_bytes(b"x")
    (root / "low_dose" / "D01_f0015.jpg").write_bytes(b"x")
    return root


def _measurement(
    cx: float, angle: float, area: float = 1000.0, sign: int = 1
) -> Measurement:
    return Measurement(
        vertebra="L3",
        contour=[[cx - 10, 10], [cx + 10, 10], [cx + 10, 30], [cx - 10, 30]],
        centroid=[cx, 20.0],
        angle_deg=angle,
        sign=sign,
        area_px2=area,
    )


def test_repeat_roundtrip(subject):
    image = subject / "low_dose" / "D01_f0015.jpg"
    session = Session(subject)
    session.open_image(image, 100, 80)
    session.add_measurement(_measurement(40.0, 2.0))
    assert session.store.frame_status(image) == "partial"

    session.open_repeat(image, "R2", 100, 80)
    assert session.active_repeat == "R2"
    assert session.frame.vertebrae == {}
    session.add_measurement(_measurement(43.0, 5.0, 1100.0))
    assert session.store.repeat_path(image, "R2").exists()
    assert "R2" in session.repeat_ids()
    assert session.store.frame_status(image) == "partial"

    primary = session.store.load_frame(image)
    repeat = session.store.load_repeat(image, "R2")
    result = compare_frames(primary, repeat)
    assert result["summary"]["n"] == 1
    assert result["summary"]["mean_distance_px"] == pytest.approx(3.0)
    assert result["summary"]["mean_angle_diff_deg"] == pytest.approx(3.0)
    assert result["summary"]["mean_area_ratio"] == pytest.approx(1.1)

    session.open_image(image, 100, 80)
    assert session.active_repeat is None
    assert "L3" in session.frame.vertebrae


def test_repeat_aggregate(subject):
    image = subject / "low_dose" / "D01_f0015.jpg"
    session = Session(subject)
    session.open_image(image, 100, 80)
    session.add_measurement(_measurement(40.0, 2.0))
    session.open_repeat(image, "R2", 100, 80)
    session.add_measurement(_measurement(43.0, 5.0, 1100.0))
    result = aggregate_repeatability(subject)
    assert result["summary"]["frames"] == 1
    assert result["summary"]["repeats"] == 1
    assert result["summary"]["pairs"] == 1
    assert result["summary"]["distance"]["mean"] == pytest.approx(3.0)
    assert result["by_vertebra"]["L3"]["angle"]["mean"] == pytest.approx(3.0)




def test_repeat_sign_flip_counts_180_degree_difference(subject):
    image = subject / "low_dose" / "D01_f0015.jpg"
    session = Session(subject)
    session.open_image(image, 100, 80)
    session.add_measurement(_measurement(40.0, 2.0, sign=1))
    session.open_repeat(image, "R2", 100, 80)
    session.add_measurement(_measurement(40.0, 2.0, sign=-1))

    result = compare_frames(
        session.store.load_frame(image), session.store.load_repeat(image, "R2")
    )
    row = result["rows"][0]
    assert row["sign_match"] is False
    assert row["sign_mismatch"] is True
    assert row["angle_diff_deg"] == pytest.approx(180.0)
    assert result["summary"]["mean_angle_diff_deg"] == pytest.approx(180.0)
    assert result["summary"]["sign_mismatch"] == 1
