import os
from pathlib import Path

os.environ.setdefault("QT_QPA_PLATFORM", "offscreen")

from lumbarlabel.core.models import Endplate, FrameAnnotation, Measurement, Template, Transform
from lumbarlabel.core.session import Session
from lumbarlabel.ui.controller import Controller, Mode


class FakeOverlay:
    def __init__(self) -> None:
        self.state = None

    def update(self) -> None:
        pass


class FakeView:
    def __init__(self, size=(400, 300)) -> None:
        self.controller = None
        self.image_size = size
        self.overlay = FakeOverlay()

    def apply_cursor(self, mode, drag_kind) -> None:
        pass


class FakeWindow:
    def __init__(self) -> None:
        self.messages: list[str] = []
        self.hints: list[str] = []
        self.onion_enabled = False
        self.confirm_result = True
        self.confirm_calls: list[tuple[str, str]] = []
        self.upcoming: list[Path] = []
        self.previous = None
        self.previous_by_vertebra: dict[str, Measurement] = {}
        self.gray = None

    def show_message(self, text: str) -> None:
        self.messages.append(text)

    def show_hint(self, text: str) -> None:
        self.hints.append(text)

    def confirm(self, title: str, text: str) -> bool:
        self.confirm_calls.append((title, text))
        return self.confirm_result

    def refresh_panels(self) -> None:
        pass

    def refresh_tree_marks(self) -> None:
        pass

    def update_mode(self, mode) -> None:
        pass

    def update_readout(self, preview, measurement=None) -> None:
        pass

    def update_history_buttons(self) -> None:
        pass

    def update_repeat_badge(self) -> None:
        pass

    def previous_frame(self):
        return self.previous

    def previous_frame_measurement(self, vertebra: str):
        return self.previous_by_vertebra.get(vertebra)

    def upcoming_images(self, count: int) -> list[Path]:
        return list(self.upcoming[:count])

    def image_gray(self):
        return self.gray


def _template(vertebra: str = "L3", version: int = 1, source: str = "high_dose/f1.jpg") -> Template:
    return Template(
        vertebra=vertebra,
        contour=[[0.0, 0.0], [20.0, 0.0], [20.0, 20.0], [0.0, 20.0]],
        centroid=[10.0, 10.0],
        area_px2=400.0,
        linear_size_px=20.0,
        endplate=Endplate(
            angle_deg=0.0,
            sign=1,
            rms_px=0.0,
            span_px=20.0,
            arc_indices=[0, 1],
            arc_points=[[0.0, 0.0], [20.0, 0.0]],
        ),
        source_image=source,
        version=version,
    )


def _measurement(
    vertebra: str,
    cx: float,
    cy: float = 100.0,
    review_state: str = "confirmed",
    lam: float = 1.0,
    version: int = 1,
    source: str = "template",
) -> Measurement:
    template = _template(vertebra, version)
    measurement = Measurement.from_template(
        template, Transform(cx=cx, cy=cy, lam=lam, phi_deg=0.0)
    )
    measurement.review_state = review_state
    measurement.source = source
    return measurement


def _setup(tmp_path: Path):
    root = tmp_path / "D01"
    (root / "high_dose").mkdir(parents=True)
    image = root / "high_dose" / "f1.jpg"
    image.write_bytes(b"x")
    session = Session(root)
    session.open_image(image, 400, 300)
    window = FakeWindow()
    view = FakeView()
    controller = Controller(window, view)
    controller.attach_session(session)
    return session, window, controller, image


def test_mode_guards_keep_active_edit(tmp_path: Path):
    session, window, controller, _image = _setup(tmp_path)
    template = _template("L3")
    session.templates["L3"] = template
    session.template_variants["L3"] = [template]
    controller.mode = Mode.CONTOUR
    controller.points = [(10.0, 10.0), (20.0, 10.0), (15.0, 20.0)]

    controller.set_vertebra("L4")
    assert controller.vertebra == "L3"
    controller.start_contour()
    controller.apply_template()
    controller.edit_template()
    controller.edit_selected()
    controller.carry_previous_frame()
    controller.confirm_frame()
    controller.confirm_selected()
    controller.delete_selected()
    controller.start_repeat("R2")
    assert controller.mode is Mode.CONTOUR
    assert controller.points == [(10.0, 10.0), (20.0, 10.0), (15.0, 20.0)]
    assert session.active_repeat is None


def test_blind_onion_isolated_and_exit_resets(tmp_path: Path):
    session, window, controller, image = _setup(tmp_path)
    primary = _measurement("L3", cx=40.0)
    session.add_measurement(primary)
    window.onion_enabled = True
    window.previous = FrameAnnotation(
        image="high_dose/f0.jpg",
        width=400,
        height=300,
        vertebrae={"L2": _measurement("L2", cx=30.0)},
    )
    controller.refresh()
    assert len(controller.onion_contours) == 1

    controller.start_repeat("R2")
    assert session.active_repeat == "R2"
    assert controller.onion_contours == []
    controller.selected = "L3"
    controller._undo.append({"label": "marker"})
    controller.update_onion()
    assert controller.onion_contours == []
    assert controller.selected == "L3"
    assert len(controller._undo) == 1

    controller.mode = Mode.CONTOUR
    controller.points = [(1.0, 1.0), (2.0, 2.0), (3.0, 3.0)]
    controller.exit_repeat()
    assert session.active_repeat is None
    assert controller.mode is Mode.IDLE
    assert controller.points == []
    assert controller.contour is None
    assert len(controller.onion_contours) == 1
    saved = session.store.load_frame(image, 400, 300)
    assert saved.vertebrae["L3"].centroid == [40.0, 100.0]

    controller.start_repeat("R3")
    controller.mode = Mode.TEMPLATE_READY
    controller.draft = _template("L3")
    window.confirm_result = False
    controller.exit_repeat()
    assert session.active_repeat == "R3"
    assert controller.mode is Mode.TEMPLATE_READY
    assert controller.draft is not None
    window.confirm_result = True
    controller.exit_repeat()
    assert session.active_repeat is None
    assert controller.mode is Mode.IDLE
    assert controller.draft is None
    assert controller.points == []


def test_batch_apply_skips_draft_and_interpolates_to_anchor(tmp_path: Path):
    root = tmp_path / "D01"
    (root / "low").mkdir(parents=True)
    images = [root / "low" / f"f{index:04d}.jpg" for index in range(1, 6)]
    for image in images:
        image.write_bytes(b"x")
    session = Session(root)
    template = _template("L3")
    session.templates["L3"] = template
    session.template_variants["L3"] = [template]
    session.open_image(images[0], 400, 300)
    session.add_measurement(_measurement("L3", cx=10.0))
    session.store.save_frame(
        images[1],
        FrameAnnotation(
            image="low/f0002.jpg",
            width=400,
            height=300,
            vertebrae={"L3": _measurement("L3", cx=999.0, review_state="draft")},
        ),
    )
    session.store.save_frame(
        images[3],
        FrameAnnotation(
            image="low/f0004.jpg",
            width=400,
            height=300,
            vertebrae={"L3": _measurement("L3", cx=30.0, review_state="confirmed")},
        ),
    )
    window = FakeWindow()
    controller = Controller(window, FakeView())
    controller.attach_session(session)
    window.upcoming = images[1:5]
    controller.batch_apply("L3", 4)
    assert session.store.load_frame(images[1], 400, 300).vertebrae["L3"].transform.cx == 999.0
    created = session.store.load_frame(images[2], 400, 300)
    assert "L3" in created.vertebrae
    assert abs(created.vertebrae["L3"].transform.cx - (10.0 + 20.0 * (2.0 / 3.0))) < 1e-3
    trailing = session.store.load_frame(images[4], 400, 300)
    assert trailing.vertebrae["L3"].transform.cx == 30.0
    message = window.messages[-1]
    assert "生成 2" in message and "跳过 2" in message and "锚点" in message


def test_batch_apply_anchor_on_immediate_next_frame(tmp_path: Path):
    root = tmp_path / "D01"
    (root / "low").mkdir(parents=True)
    images = [root / "low" / f"f{index:04d}.jpg" for index in range(1, 5)]
    for image in images:
        image.write_bytes(b"x")
    session = Session(root)
    template = _template("L3")
    session.templates["L3"] = template
    session.template_variants["L3"] = [template]
    session.open_image(images[0], 400, 300)
    session.add_measurement(_measurement("L3", cx=50.0))
    session.store.save_frame(
        images[1],
        FrameAnnotation(
            image="low/f0002.jpg",
            width=400,
            height=300,
            vertebrae={"L3": _measurement("L3", cx=100.0, review_state="confirmed")},
        ),
    )
    window = FakeWindow()
    controller = Controller(window, FakeView())
    controller.attach_session(session)
    window.upcoming = images[1:4]
    controller.batch_apply("L3", 3)
    assert session.store.load_frame(images[2], 400, 300).vertebrae["L3"].transform.cx == 100.0
    assert session.store.load_frame(images[3], 400, 300).vertebrae["L3"].transform.cx == 100.0
    message = window.messages[-1]
    assert "生成 2" in message and "跳过 1" in message and "锚点" in message


def test_controller_arc_selection_uses_geometric_length(tmp_path: Path):
    import numpy as np

    session, window, controller, _image = _setup(tmp_path)
    controller.contour = np.array(
        [[0.0, 0.0], [0.0, 100.0], [100.0, 100.0], [75.0, 75.0], [50.0, 50.0], [25.0, 25.0]]
    )
    controller.mode = Mode.ENDPOINT_B
    controller.start_index = 0
    controller.hover_index = 2
    controller.arc_long = False
    arc = controller._current_arc()
    assert arc is not None and len(arc) == 5
    assert arc[1].tolist() == [25.0, 25.0]


def test_confirm_selected_rolls_back_in_place_mutation_on_write_failure(tmp_path: Path):
    session, window, controller, _image = _setup(tmp_path)
    session.add_measurement(_measurement("L3", cx=40.0, review_state="draft"))
    controller.selected = "L3"
    original = session.store.save_frame

    def fail(*_args, **_kwargs):
        raise OSError("disk full")

    session.store.save_frame = fail
    try:
        controller.confirm_selected()
    finally:
        session.store.save_frame = original
    assert session.measurement("L3").review_state == "draft"
    assert any("失败" in message for message in window.messages)


def test_select_template_write_failure_rolls_back(tmp_path: Path):
    session, window, controller, _image = _setup(tmp_path)
    first = _template("L3", version=1, source="high_dose/f1.jpg")
    second = _template("L3", version=2, source="high_dose/f2.jpg")
    session.templates["L3"] = first
    session.template_variants["L3"] = [first, second]

    def fail(*_args, **_kwargs):
        raise OSError("read only")

    session.store.save_templates = fail
    controller.select_template(second.source_image)
    assert session.template("L3") is first
    assert any("切换模板失败" in message for message in window.messages)


def test_confirm_ai_drafts_only_confirms_llm_and_is_undoable(tmp_path: Path):
    import numpy as np

    session, window, controller, image = _setup(tmp_path)
    gray = np.zeros((300, 400), dtype=np.uint8)
    gray[40:160, 20:80] = 255
    window.gray = gray
    session.add_measurement(_measurement("L3", cx=40.0, review_state="draft", source="llm"))
    session.add_measurement(_measurement("L4", cx=60.0, review_state="draft"))
    session.add_measurement(
        _measurement("L2", cx=30.0, review_state="draft", source="LLM-visual")
    )
    session.add_measurement(
        _measurement("L5", cx=80.0, review_state="confirmed", source="llm")
    )

    controller.confirm_ai_drafts()
    assert session.measurement("L3").review_state == "confirmed"
    assert session.measurement("L3").edge_score is not None
    assert session.measurement("L2").review_state == "confirmed"
    assert session.measurement("L4").review_state == "draft"
    assert session.measurement("L4").edge_score is None
    assert session.measurement("L5").review_state == "confirmed"
    assert controller._undo[-1]["label"] == "接受 AI 草稿"
    assert any("2 个 AI 草稿" in message for message in window.messages)
    saved = session.store.load_frame(image, 400, 300)
    assert saved.vertebrae["L3"].review_state == "confirmed"
    assert saved.vertebrae["L4"].review_state == "draft"

    controller.undo()
    assert session.measurement("L3").review_state == "draft"
    assert session.measurement("L2").review_state == "draft"
    assert session.measurement("L4").review_state == "draft"


def test_confirm_ai_drafts_without_ai_reports_message(tmp_path: Path):
    session, window, controller, _image = _setup(tmp_path)
    session.add_measurement(_measurement("L3", cx=40.0, review_state="draft"))

    controller.confirm_ai_drafts()
    assert session.measurement("L3").review_state == "draft"
    assert window.messages[-1] == "当前帧没有待确认的 AI 草稿"
    assert not controller.can_undo


def test_confirm_ai_drafts_rolls_back_on_save_failure(tmp_path: Path):
    session, window, controller, _image = _setup(tmp_path)
    session.add_measurement(_measurement("L3", cx=40.0, review_state="draft", source="llm"))
    original = session.store.save_frame

    def fail(*_args, **_kwargs):
        raise OSError("disk full")

    session.store.save_frame = fail
    try:
        controller.confirm_ai_drafts()
    finally:
        session.store.save_frame = original
    assert session.measurement("L3").review_state == "draft"
    assert any("失败" in message for message in window.messages)


def test_confirm_ai_drafts_rejects_non_idle_mode(tmp_path: Path):
    session, window, controller, _image = _setup(tmp_path)
    session.add_measurement(_measurement("L3", cx=40.0, review_state="draft", source="llm"))
    controller.mode = Mode.CONTOUR
    controller.points = [(1.0, 1.0), (2.0, 2.0), (3.0, 3.0)]

    controller.confirm_ai_drafts()
    assert session.measurement("L3").review_state == "draft"
    assert controller.mode is Mode.CONTOUR
    assert not controller.can_undo
    assert any("请先完成或取消当前操作" in message for message in window.messages)
