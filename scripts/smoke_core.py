"""Smoke test without pytest: geometry + template + store round-trip."""
from __future__ import annotations

import json
import math
import sys
import tempfile
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "src"))

import numpy as np

from lumbarlabel.core import geometry
from lumbarlabel.core.models import FrameAnnotation, Measurement, Template, Transform
from lumbarlabel.core.session import Session
from lumbarlabel.core.store import SubjectStore, scan_subject


def check(condition, message: str) -> None:
    if not condition:
        raise AssertionError(message)
    print(f"ok  {message}")


def main() -> int:
    square = [[0, 0], [10, 0], [10, 10], [0, 10]]
    check(abs(geometry.polygon_area(square) - 100.0) < 1e-9, "polygon area")
    c = geometry.polygon_centroid(square)
    check(abs(c[0] - 5.0) < 1e-9 and abs(c[1] - 5.0) < 1e-9, "polygon centroid")
    check(geometry.is_self_intersecting([[0, 0], [10, 10], [10, 0], [0, 10]]), "self-intersection")
    check(not geometry.is_self_intersecting(square), "simple polygon accepted")
    check(geometry.arc_indices(10, 2, 5) == [2, 3, 4, 5], "short arc")
    check(geometry.arc_indices(10, 2, 5, long=True) == [2, 1, 0, 9, 8, 7, 6, 5], "long arc")
    check(abs(geometry.wrap_deg(100.0) + 80.0) < 1e-9, "angle wrap")
    pts = [[i, 0.0] for i in range(11)]
    check(abs(geometry.fit_line(pts).angle_rad) < 1e-9, "line fit angle")
    out = geometry.similarity_apply([[1.0, 0.0]], [0.0, 0.0], [10.0, 0.0], 2.0, 90.0)
    check(np.allclose(out[0], [10.0, 2.0]), "similarity transform")

    with tempfile.TemporaryDirectory() as tmp:
        root = Path(tmp) / "D01"
        (root / "high_dose").mkdir(parents=True)
        (root / "low_dose").mkdir(parents=True)
        for name in ["D01-R02.jpg", "D01-R01.jpg"]:
            (root / "high_dose" / name).write_bytes(b"x")
        for idx in [90, 15]:
            (root / "low_dose" / f"D01_f{idx:04d}.jpg").write_bytes(b"x")
        series = scan_subject(root)
        check([s.name for s in series] == ["high_dose", "low_dose"], "series detection")
        check([p.name for p in series[1].images] == ["D01_f0015.jpg", "D01_f0090.jpg"], "natural sort")

        template = Template.build("L3", [[0, 0], [40, 0], [40, 30], [0, 30]], [0, 1], "high_dose/D01-R01.jpg")
        check(abs(template.area_px2 - 1200.0) < 1e-9, "template area")
        check(abs(template.endplate.angle_deg) < 1e-9, "template endplate angle")

        session = Session(root)
        saved = session.save_template(template)
        check(saved.version == 1, "template version 1")
        again = Session(root)
        check("L3" in again.templates, "template reload")

        image = root / "low_dose" / "D01_f0015.jpg"
        again.open_image(image, 100, 80)
        measurement = Measurement.from_template(saved, Transform(cx=12, cy=34, lam=1.5, phi_deg=20))
        again.add_measurement(measurement)
        reread = Session(root)
        reread.open_image(image, 100, 80)
        m = reread.frame.vertebrae["L3"]
        check(abs(m.centroid[0] - 12) < 1e-9 and abs(m.centroid[1] - 34) < 1e-9, "measurement centroid")
        check(abs(m.area_px2 - 1200 * 2.25) < 1e-6, "measurement area scaling")
        check(abs(m.angle_deg - 20) < 1e-6, "measurement angle")
        payload = json.loads((root / ".anno" / "templates.json").read_text(encoding="utf-8"))
        check(payload["schema"] == "lumbarlabel/templates/2", "templates schema")
        check(len(payload["templates"]["L3"]["contour"]) == 4, "template persisted")

    print("\nALL CORE CHECKS PASSED")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
