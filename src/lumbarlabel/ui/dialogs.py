"""Small modal dialogs."""
from __future__ import annotations

from PySide6.QtCore import Qt
from PySide6.QtWidgets import (
    QAbstractItemView,
    QComboBox,
    QDialog,
    QDialogButtonBox,
    QFormLayout,
    QHeaderView,
    QLabel,
    QLineEdit,
    QPushButton,
    QSpinBox,
    QTableWidget,
    QTableWidgetItem,
    QVBoxLayout,
)

from ..core.models import Measurement, MissingRecord
from ..core.qc import QCIssue
from ..core.series import ACTIONS, PHASES, Branch

REASONS = [
    ("出视野", "out_of_view"),
    ("遮挡", "occluded"),
    ("模糊/低剂量", "blurred"),
    ("终板不可见", "endplate_not_visible"),
    ("模板适配失败", "template_fail"),
    ("其他", "other"),
]
STATUS = [("已测量", "measured"), ("缺失", "missing"), ("未尝试", "not_attempted")]
QC_KIND_LABELS = {
    "angle_jump": "角度跳变",
    "centroid_shift": "质心位移",
    "lambda_jump": "λ跳变",
    "sign_flip": "sign 翻转",
    "low_edge_score": "边缘贴合低",
}


class MissingDialog(QDialog):
    def __init__(
        self,
        vertebra: str,
        record: MissingRecord | None = None,
        measurement: Measurement | None = None,
        parent=None,
    ) -> None:
        super().__init__(parent)
        self.setWindowTitle(f"{vertebra} · 可见性")
        self.setModal(True)
        self.setMinimumWidth(360)
        self.clear_requested = False
        self._record = record
        self._measurement = measurement
        self.vertebra = vertebra

        layout = QVBoxLayout(self)
        layout.setContentsMargins(16, 14, 16, 12)
        layout.setSpacing(10)

        title = QLabel(f"{vertebra} 的可见性")
        title.setStyleSheet("font-size:14px; font-weight:600;")
        layout.addWidget(title)
        if measurement is not None:
            warning = QLabel(
                "位置选“缺失”会移除当前测量；只把方向设为缺失会保留轮廓/质心（可撤销）。"
            )
            warning.setWordWrap(True)
            warning.setStyleSheet("color:#fbbf24; font-size:11px;")
            layout.addWidget(warning)

        form = QFormLayout()
        form.setSpacing(8)
        self.position = QComboBox()
        self.direction = QComboBox()
        for label, value in STATUS:
            self.position.addItem(label, value)
            self.direction.addItem(label, value)
        self.reason = QComboBox()
        for label, value in REASONS:
            self.reason.addItem(label, value)
        self.note = QLineEdit()
        self.note.setPlaceholderText("可选备注（如：与 L3 重叠、图像截断）")
        form.addRow("位置", self.position)
        form.addRow("方向", self.direction)
        form.addRow("原因", self.reason)
        form.addRow("备注", self.note)
        layout.addLayout(form)

        if record is not None:
            self.position.setCurrentIndex(max(0, self.position.findData(record.position)))
            self.direction.setCurrentIndex(max(0, self.direction.findData(record.direction)))
            self.reason.setCurrentIndex(max(0, self.reason.findData(record.reason)))
            self.note.setText(record.note)
        elif measurement is not None:
            self.position.setCurrentIndex(
                max(0, self.position.findData(measurement.position_status))
            )
            self.direction.setCurrentIndex(
                max(0, self.direction.findData(measurement.direction_status))
            )
            if measurement.missing_reason:
                self.reason.setCurrentIndex(
                    max(0, self.reason.findData(measurement.missing_reason))
                )
            else:
                self.reason.setCurrentIndex(max(0, self.reason.findData("occluded")))
        else:
            self.position.setCurrentIndex(max(0, self.position.findData("missing")))
            self.direction.setCurrentIndex(max(0, self.direction.findData("missing")))
            self.reason.setCurrentIndex(max(0, self.reason.findData("occluded")))

        buttons = QDialogButtonBox()
        ok = buttons.addButton("确定", QDialogButtonBox.AcceptRole)
        cancel = buttons.addButton("取消", QDialogButtonBox.RejectRole)
        ok.setObjectName("Primary")
        has_missing = record is not None or (
            measurement is not None
            and (
                measurement.position_status != "measured"
                or measurement.direction_status != "measured"
            )
        )
        if has_missing:
            clear = QPushButton("清除缺失")
            clear.setObjectName("Danger")
            buttons.addButton(clear, QDialogButtonBox.ActionRole)
            clear.clicked.connect(self._clear)
        buttons.accepted.connect(self.accept)
        buttons.rejected.connect(self.reject)
        layout.addWidget(buttons)
        self.buttons = buttons

    def _clear(self) -> None:
        self.clear_requested = True
        self.accept()

    def value(self) -> MissingRecord:
        return MissingRecord(
            vertebra=self.vertebra,
            position=str(self.position.currentData()),
            direction=str(self.direction.currentData()),
            reason=str(self.reason.currentData()),
            note=self.note.text().strip(),
            anchor=self._record.anchor if self._record is not None else None,
        )


class BatchApplyDialog(QDialog):
    def __init__(self, vertebra: str, parent=None) -> None:
        super().__init__(parent)
        self.setWindowTitle(f"{vertebra} · 批量应用模板")
        self.setModal(True)
        self.setMinimumWidth(360)
        self.vertebra = vertebra
        layout = QVBoxLayout(self)
        layout.setContentsMargins(16, 14, 16, 12)
        layout.setSpacing(10)
        title = QLabel(f"批量应用 {vertebra} 模板")
        title.setStyleSheet("font-size:14px; font-weight:600;")
        layout.addWidget(title)
        info = QLabel(
            "从当前帧的下一帧开始，依次沿用上一帧结果生成草稿，最多应用到 N 帧。"
            "已有该椎体标注/缺失的帧会跳过；草稿需要在“当前帧”卡片中逐帧确认。"
        )
        info.setWordWrap(True)
        info.setStyleSheet("color:#93a4bf; font-size:11px;")
        layout.addWidget(info)
        form = QFormLayout()
        self.count = QSpinBox()
        self.count.setRange(1, 50)
        self.count.setValue(5)
        form.addRow("后续帧数", self.count)
        layout.addLayout(form)
        buttons = QDialogButtonBox()
        ok = buttons.addButton("生成草稿", QDialogButtonBox.AcceptRole)
        ok.setObjectName("Primary")
        buttons.addButton("取消", QDialogButtonBox.RejectRole)
        buttons.accepted.connect(self.accept)
        buttons.rejected.connect(self.reject)
        layout.addWidget(buttons)

    def value(self) -> int:
        return int(self.count.value())


class BranchDialog(QDialog):
    def __init__(
        self,
        series: str,
        images,
        branch: Branch | None = None,
        start: str | None = None,
        end: str | None = None,
        parent=None,
    ) -> None:
        super().__init__(parent)
        self.setWindowTitle(f"{series} · 动作分支")
        self.setModal(True)
        self.setMinimumWidth(420)
        self.delete_requested = False
        self._branch = branch
        self._images = list(images)
        layout = QVBoxLayout(self)
        layout.setContentsMargins(16, 14, 16, 12)
        layout.setSpacing(10)
        title = QLabel("标记一段动作分支")
        title.setStyleSheet("font-size:14px; font-weight:600;")
        layout.addWidget(title)
        info = QLabel(
            "两端帧作为分支边界，中间帧自动属于该分支；去程终点与回程起点可以是同一帧。"
        )
        info.setWordWrap(True)
        info.setStyleSheet("color:#93a4bf; font-size:11px;")
        layout.addWidget(info)
        form = QFormLayout()
        form.setSpacing(8)
        self.action = QComboBox()
        for label, value in ACTIONS:
            self.action.addItem(label, value)
        self.phase = QComboBox()
        for label, value in PHASES:
            self.phase.addItem(label, value)
        self.start = QComboBox()
        self.end = QComboBox()
        for image in self._images:
            self.start.addItem(image.name, image.stem)
            self.end.addItem(image.name, image.stem)
        form.addRow("动作", self.action)
        form.addRow("阶段", self.phase)
        form.addRow("起点帧", self.start)
        form.addRow("终点帧", self.end)
        layout.addLayout(form)
        if branch is not None:
            self.action.setCurrentIndex(max(0, self.action.findData(branch.action)))
            self.phase.setCurrentIndex(max(0, self.phase.findData(branch.phase)))
            self._select(self.start, branch.start)
            self._select(self.end, branch.end)
        else:
            self._select(self.start, start or (self._images[0].stem if self._images else ""))
            self._select(self.end, end or (self._images[-1].stem if self._images else ""))
        buttons = QDialogButtonBox()
        ok = buttons.addButton("保存分支", QDialogButtonBox.AcceptRole)
        ok.setObjectName("Primary")
        buttons.addButton("取消", QDialogButtonBox.RejectRole)
        if branch is not None:
            delete = QPushButton("删除此分支")
            delete.setObjectName("Danger")
            buttons.addButton(delete, QDialogButtonBox.ActionRole)
            delete.clicked.connect(self._delete)
        buttons.accepted.connect(self.accept)
        buttons.rejected.connect(self.reject)
        layout.addWidget(buttons)

    def _select(self, combo: QComboBox, stem: str) -> None:
        index = combo.findData(stem)
        if index >= 0:
            combo.setCurrentIndex(index)

    def _delete(self) -> None:
        self.delete_requested = True
        self.accept()

    def value(self) -> Branch:
        return Branch(
            action=str(self.action.currentData()),
            phase=str(self.phase.currentData()),
            start=str(self.start.currentData()),
            end=str(self.end.currentData()),
        )


class QCDialog(QDialog):
    def __init__(self, issues: list[QCIssue], parent=None) -> None:
        super().__init__(parent)
        self.setWindowTitle("可疑帧检查")
        self.setModal(True)
        self.resize(820, 460)
        self._issues = list(issues)
        layout = QVBoxLayout(self)
        layout.setContentsMargins(14, 12, 14, 10)
        layout.setSpacing(8)
        title = QLabel(f"发现 {len(self._issues)} 条可疑记录")
        title.setStyleSheet("font-size:14px; font-weight:600;")
        layout.addWidget(title)
        hint = QLabel("按帧序对比同椎体的上一已标注帧；双击一行跳到该帧。")
        hint.setStyleSheet("color:#93a4bf; font-size:11px;")
        layout.addWidget(hint)
        self.table = QTableWidget(0, 7)
        self.table.setHorizontalHeaderLabels(
            ["序列", "帧", "椎体", "类型", "当前", "参考", "说明"]
        )
        self.table.setSelectionBehavior(QTableWidget.SelectRows)
        self.table.setSelectionMode(QTableWidget.SingleSelection)
        self.table.setEditTriggers(QAbstractItemView.NoEditTriggers)
        self.table.verticalHeader().setVisible(False)
        header = self.table.horizontalHeader()
        header.setSectionResizeMode(QHeaderView.ResizeToContents)
        header.setStretchLastSection(True)
        for issue in self._issues:
            row = self.table.rowCount()
            self.table.insertRow(row)
            values = [
                issue.series,
                issue.frame,
                issue.vertebra,
                QC_KIND_LABELS.get(issue.kind, issue.kind),
                f"{issue.value:.2f}",
                issue.reference,
                issue.message,
            ]
            for column, value in enumerate(values):
                self.table.setItem(row, column, QTableWidgetItem(str(value)))
        self.table.doubleClicked.connect(self._on_double_clicked)
        layout.addWidget(self.table, 1)
        buttons = QDialogButtonBox()
        jump = buttons.addButton("跳到帧", QDialogButtonBox.AcceptRole)
        jump.setObjectName("Primary")
        buttons.addButton("关闭", QDialogButtonBox.RejectRole)
        buttons.accepted.connect(self.accept)
        buttons.rejected.connect(self.reject)
        layout.addWidget(buttons)

    def _on_double_clicked(self, index) -> None:
        row = index.row() if index is not None and index.isValid() else -1
        if 0 <= row < len(self._issues):
            self.table.setCurrentCell(row, 0)
            self.accept()

    def selected_issue(self) -> QCIssue | None:
        row = self.table.currentRow()
        if 0 <= row < len(self._issues):
            return self._issues[row]
        return None


class RepeatAggregateDialog(QDialog):
    def __init__(self, result: dict, parent=None) -> None:
        super().__init__(parent)
        self.setWindowTitle("盲标跨帧汇总")
        self.setModal(True)
        self.resize(1040, 430)
        summary = result.get("summary", {})
        layout = QVBoxLayout(self)
        layout.setContentsMargins(16, 14, 16, 12)
        layout.setSpacing(9)
        heading = QLabel("盲标跨帧重复性")
        heading.setStyleSheet("font-size:14px; font-weight:600;")
        layout.addWidget(heading)
        distance = summary.get("distance", {})
        angle = summary.get("angle", {})
        ratio = summary.get("area_ratio", {})
        parts = [
            f"帧 {summary.get('frames', 0)}",
            f"副本 {summary.get('repeats', 0)}",
            f"配对 {summary.get('pairs', 0)}",
        ]
        def summary_text(label: str, stats: dict, unit: str, digits: int) -> str | None:
            if stats.get("mean") is None:
                return None
            text = (
                f"{label} {stats['mean']:.{digits}f} ± "
                f"{stats.get('std') or 0:.{digits}f}{unit}"
            )
            if stats.get("max") is not None:
                text += f"（最大 {stats['max']:.{digits}f}）"
            return text

        for label, stats, unit, digits in (
            ("质心", distance, " px", 2),
            ("角度", angle, "°", 2),
            ("面积比", ratio, "", 3),
        ):
            text = summary_text(label, stats, unit, digits)
            if text is not None:
                parts.append(text)
        if summary.get("missing_in_repeat"):
            parts.append(f"重复缺失 {summary['missing_in_repeat']}")
        note = QLabel(" · ".join(parts))
        note.setWordWrap(True)
        note.setStyleSheet("color:#93a4bf; font-size:11px;")
        layout.addWidget(note)
        table = QTableWidget(0, 11)
        table.setHorizontalHeaderLabels(
            [
                "椎体", "配对",
                "质心均值 px", "质心 SD", "质心最大 px",
                "角度均值 °", "角度 SD", "角度最大 °",
                "面积比均值", "面积比 SD", "面积比最大",
            ]
        )
        table.verticalHeader().setVisible(False)
        table.setEditTriggers(QAbstractItemView.NoEditTriggers)
        table.setSelectionMode(QAbstractItemView.NoSelection)
        table.horizontalHeader().setSectionResizeMode(QHeaderView.Stretch)
        self.table = table

        def fmt(stats: dict, key: str, digits: int) -> str:
            value = stats.get(key)
            return "—" if value is None else f"{value:.{digits}f}"

        for vertebra, item in result.get("by_vertebra", {}).items():
            d = item.get("distance", {})
            a = item.get("angle", {})
            r = item.get("area_ratio", {})
            row = table.rowCount()
            table.insertRow(row)
            values = [
                vertebra,
                str(item.get("pairs", 0)),
                fmt(d, "mean", 2),
                fmt(d, "std", 2),
                fmt(d, "max", 2),
                fmt(a, "mean", 2),
                fmt(a, "std", 2),
                fmt(a, "max", 2),
                fmt(r, "mean", 3),
                fmt(r, "std", 3),
                fmt(r, "max", 3),
            ]
            for column, value in enumerate(values):
                cell = QTableWidgetItem(value)
                if column:
                    cell.setTextAlignment(Qt.AlignCenter)
                table.setItem(row, column, cell)
        layout.addWidget(table, 1)
        buttons = QDialogButtonBox()
        buttons.addButton("关闭", QDialogButtonBox.RejectRole)
        buttons.rejected.connect(self.reject)
        layout.addWidget(buttons)





class RepeatCompareDialog(QDialog):
    def __init__(self, title: str, result: dict, parent=None) -> None:
        super().__init__(parent)
        self.setWindowTitle(title)
        self.setModal(True)
        self.resize(680, 430)
        layout = QVBoxLayout(self)
        layout.setContentsMargins(16, 14, 16, 12)
        layout.setSpacing(10)
        heading = QLabel(title)
        heading.setStyleSheet("font-size:14px; font-weight:600;")
        layout.addWidget(heading)
        summary = result.get("summary", {})
        parts = [f"配对椎体 {summary.get('n', 0)}"]
        if summary.get("mean_distance_px") is not None:
            parts.append(f"质心距离均值 {summary['mean_distance_px']:.2f} px")
        if summary.get("mean_angle_diff_deg") is not None:
            parts.append(f"角度差均值 {summary['mean_angle_diff_deg']:.2f}°")
        if summary.get("mean_area_ratio") is not None:
            parts.append(f"面积比均值 {summary['mean_area_ratio']:.3f}")
        if summary.get("missing_in_repeat"):
            parts.append(f"缺失副本 {summary['missing_in_repeat']}")
        note = QLabel(" · ".join(parts))
        note.setStyleSheet("color:#93a4bf; font-size:11px;")
        layout.addWidget(note)

        table = QTableWidget(0, 8)
        table.setHorizontalHeaderLabels(
            [
                "椎体", "状态", "sign 一致",
                "质心距离 px", "角度差 °", "面积比", "原始角度", "重复角度",
            ]
        )
        table.verticalHeader().setVisible(False)
        table.setEditTriggers(QAbstractItemView.NoEditTriggers)
        table.setSelectionMode(QAbstractItemView.NoSelection)
        table.horizontalHeader().setSectionResizeMode(QHeaderView.Stretch)
        status_labels = {
            "both": "配对",
            "missing_in_repeat": "重复缺失",
            "missing_in_primary": "原始缺失",
        }

        def sign_label(row: dict) -> str:
            sign_match = row.get("sign_match")
            if sign_match is not None:
                return "一致" if bool(sign_match) else "不一致"
            sign_mismatch = row.get("sign_mismatch")
            if sign_mismatch is not None:
                return "不一致" if bool(sign_mismatch) else "一致"
            return "—"

        rows = result.get("rows", [])
        table.setRowCount(len(rows))
        for row_index, row in enumerate(rows):
            values = [
                row.get("vertebra", ""),
                status_labels.get(row.get("status"), row.get("status", "")),
                sign_label(row),
                "—" if row.get("distance_px") is None else f"{row['distance_px']:.2f}",
                "—" if row.get("angle_diff_deg") is None else f"{row['angle_diff_deg']:.2f}",
                "—" if row.get("area_ratio") is None else f"{row['area_ratio']:.3f}",
                "—" if row.get("primary_angle") is None else f"{row['primary_angle']:+.1f}°",
                "—" if row.get("repeat_angle") is None else f"{row['repeat_angle']:+.1f}°",
            ]
            for column, value in enumerate(values):
                item = QTableWidgetItem(str(value))
                if column in (2, 3, 4, 5, 6, 7):
                    item.setTextAlignment(Qt.AlignCenter)
                table.setItem(row_index, column, item)
        layout.addWidget(table, 1)
        buttons = QDialogButtonBox()
        buttons.addButton("关闭", QDialogButtonBox.RejectRole)
        buttons.rejected.connect(self.reject)
        layout.addWidget(buttons)


