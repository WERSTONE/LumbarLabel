from pathlib import Path

from lumbarlabel.core.models import Measurement, Transform
from lumbarlabel.core.qc import scan_subject_qc
from lumbarlabel.core.session import Session


def _measurement(angle, cx, cy, lam, sign, edge):
    return Measurement(
        vertebra="L3",
        contour=[[cx - 10, cy - 10], [cx + 10, cy - 10], [cx + 10, cy + 10], [cx - 10, cy + 10]],
        centroid=[cx, cy],
        angle_deg=angle,
        sign=sign,
        area_px2=400.0 * lam * lam,
        transform=Transform(cx=cx, cy=cy, lam=lam, phi_deg=0.0),
        edge_score=edge,
    )


def test_qc_flags_angle_shift_lambda_sign_and_edge(tmp_path: Path):
    root = tmp_path / "0001"
    (root / "low").mkdir(parents=True)
    for index in range(1, 4):
        (root / "low" / f"f{index:04d}.jpg").write_bytes(b"x")
    session = Session(root)
    frames = [
        _measurement(0, 100, 100, 1.0, 1, 0.8),
        _measurement(4, 102, 101, 1.02, 1, 0.7),
        _measurement(80, 180, 170, 1.8, -1, 0.1),
    ]
    for index, measurement in enumerate(frames, start=1):
        session.open_image(root / "low" / f"f{index:04d}.jpg", 400, 300)
        session.add_measurement(measurement)
    kinds = {issue.kind for issue in scan_subject_qc(root)}
    assert {"angle_jump", "centroid_shift", "lambda_jump", "sign_flip", "low_edge_score"} <= kinds
