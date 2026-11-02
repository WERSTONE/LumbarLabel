from pathlib import Path

from lumbarlabel.core.series import Branch, SeriesMeta
from lumbarlabel.core.session import Session
from lumbarlabel.core.store import SubjectStore


def test_branch_membership_is_inclusive_and_can_overlap():
    meta = SeriesMeta(
        series="low",
        branches=[
            Branch("flexion", "outbound", "f0001", "f0150"),
            Branch("flexion", "return", "f0150", "f0300"),
        ],
    )
    assert meta.branches_for("f0001") == [meta.branches[0]]
    assert len(meta.branches_for("f0150")) == 2
    assert meta.branches_for("f0300") == [meta.branches[1]]
    assert meta.branches_for("f0301") == []
    assert meta.branches[0].label == "前屈去程"


def test_series_meta_roundtrip(tmp_path: Path):
    root = tmp_path / "0001"
    (root / "low").mkdir(parents=True)
    store = SubjectStore(root)
    meta = SeriesMeta(
        series="low",
        position="standing",
        visible_range="L1-S1",
        branches=[Branch("extension", "return", "f0001", "f0100")],
    )
    store.save_series_meta({"low": meta})
    loaded = store.load_series_meta()
    assert loaded["low"].position == "standing"
    assert loaded["low"].branches[0].action == "extension"
    assert loaded["low"].branches[0].phase == "return"


def test_session_series_meta(tmp_path: Path):
    root = tmp_path / "0001"
    (root / "low").mkdir(parents=True)
    session = Session(root)
    meta = session.series_meta_for("low")
    meta.branches.append(Branch("flexion", "outbound", "f0001", "f0010"))
    session.save_series_meta(meta)
    again = Session(root)
    assert again.series_meta["low"].branches[0].start == "f0001"
