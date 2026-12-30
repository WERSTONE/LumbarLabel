"""QC, review queue, export and repeatability read/delete endpoints."""
from __future__ import annotations

from datetime import datetime
import html
import io
from pathlib import Path
import shutil
import tempfile
from typing import Any
import zipfile

from PIL import Image

from ..core import export as core_export
from ..core import export_history, mcp_ops, qc_settings
from ..core.models import FrameAnnotation, VERTEBRAE, frame_status
from ..core.qc import scan_subject_qc
from ..core.repeatability import aggregate_repeatability, compare_frames
from ..core.session import Session
from ..core.store import SubjectStore, scan_subject
from .common import (
    ApiError,
    _parse_repeat,
    _query_bool,
    _query_int,
    _query_value,
)

def _export_scope_from_query(
    query: dict[str, list[str]],
) -> tuple[str | None, str | None, str | None]:
    series = _query_value(query, "series", required=False, default=None)
    frame_start = _query_value(query, "frame_start", required=False, default=None)
    frame_end = _query_value(query, "frame_end", required=False, default=None)
    return series, frame_start, frame_end


def _qc_payload(
    state: ApiState, query: dict[str, list[str]]
) -> dict[str, Any]:
    subject = _query_value(query, "subject", required=True)
    series = _query_value(query, "series", required=False, default=None)
    repeat = _parse_repeat(
        _query_value(query, "repeat", required=False, default=None),
        "query parameter 'repeat'",
    )
    limit = _query_int(query, "limit", default=1000)
    if limit is None:
        limit = 1000
    if int(limit) < 1 or int(limit) > 5000:
        raise ApiError(
            400,
            "query parameter 'limit' must be between 1 and 5000",
            f"got limit={limit}",
        )
    limit = int(limit)
    root = mcp_ops.resolve_subject(subject, state.data_root)
    settings = qc_settings.get_settings(root)
    all_issues = scan_subject_qc(
        root,
        series=series,
        repeat=repeat,
        **qc_settings.threshold_kwargs(settings["thresholds"]),
    )
    issues = qc_settings.filter_issues(all_issues, settings["ignored"])
    ignored_count = len(all_issues) - len(issues)
    total = len(issues)
    page = issues[:limit]
    payload = {
        "subject": root.name,
        "count": total,
        "total": total,
        "truncated": total > len(page),
        "issues": [issue.to_dict() for issue in page],
    }
    if ignored_count:
        payload["ignored_count"] = ignored_count
    return payload


def _review_queue_item_records(
    root: Path, store: SubjectStore, series, image: Path, repeat: str | None
) -> list[dict[str, Any]]:
    if repeat is not None:
        if not store.repeat_path(image, repeat).exists():
            return []
        frame = store.load_repeat(image, repeat)
    else:
        if not store.is_annotated(image):
            return []
        frame = store.load_frame(image)
    frame_items: list[dict[str, Any]] = []
    vertebra_keys = sorted(
        set(frame.vertebrae) | set(frame.missing),
        key=lambda v: (
            VERTEBRAE.index(v) if v in VERTEBRAE else len(VERTEBRAE),
            v,
        ),
    )
    for vertebra in vertebra_keys:
        measurement = frame.vertebrae.get(vertebra)
        if measurement is not None and measurement.review_state == "draft":
            source = str(measurement.source or "")
            is_ai = source.lower().startswith("llm")
            lam = (
                float(measurement.transform.lam)
                if measurement.transform is not None
                else 1.0
            )
            frame_items.append(
                {
                    "subject": root.name,
                    "record_type": "measurement",
                    "series": series.name,
                    "frame": image.name,
                    "vertebra": vertebra,
                    "source": measurement.source,
                    "ai": is_ai,
                    "review_state": measurement.review_state,
                    "angle_deg": float(measurement.angle_deg),
                    "lam": lam,
                    "centroid": [
                        float(measurement.centroid[0]),
                        float(measurement.centroid[1]),
                    ],
                    "edge_score": measurement.edge_score,
                    "template_version": int(measurement.template_version),
                    "template_source": measurement.template_source,
                }
            )
        record = frame.missing.get(vertebra)
        if record is not None and record.review_state == "draft":
            source = str(record.source or "")
            is_ai = source.lower().startswith("llm")
            frame_items.append(
                {
                    "subject": root.name,
                    "record_type": "missing",
                    "series": series.name,
                    "frame": image.name,
                    "vertebra": vertebra,
                    "source": record.source,
                    "ai": is_ai,
                    "review_state": record.review_state,
                    "missing_reason": record.reason,
                    "note": record.note,
                }
            )
    return frame_items


def _review_queue_payload(
    state: ApiState, query: dict[str, list[str]]
) -> dict[str, Any]:
    subject = _query_value(query, "subject", required=False, default=None)
    series_filter = _query_value(query, "series", required=False, default=None)
    kind_filter = (_query_value(query, "kind", required=False, default=None) or "all").strip().lower()
    if kind_filter not in {"all", "ai", "manual", "missing"}:
        raise ApiError(
            400,
            "query parameter 'kind' must be one of: all, ai, manual, missing",
            f"got kind={kind_filter!r}",
        )
    repeat = _parse_repeat(
        _query_value(query, "repeat", required=False, default=None),
        "query parameter 'repeat'",
    )
    if repeat is not None and not subject:
        raise ApiError(
            400,
            "query parameter 'repeat' requires 'subject'",
            "repeat scope is per-subject; pass subject together with repeat",
        )
    limit = _query_int(query, "limit", default=500)
    if limit is None:
        limit = 500
    if int(limit) < 1 or int(limit) > 2000:
        raise ApiError(
            400,
            "query parameter 'limit' must be between 1 and 2000",
            f"got limit={limit}",
        )
    offset = _query_int(query, "offset", default=0)
    if offset is None:
        offset = 0
    if int(offset) < 0:
        raise ApiError(
            400,
            "query parameter 'offset' must be >= 0",
            f"got offset={offset}",
        )
    limit = int(limit)
    offset = int(offset)

    if subject:
        root = mcp_ops.resolve_subject(subject, state.data_root)
        roots = [root]
        response_subject: str | None = root.name
    else:
        data_root = Path(state.data_root)
        resolved_root = data_root.resolve() if data_root.is_dir() else None
        roots = []
        if resolved_root is not None:
            for child in sorted(data_root.iterdir(), key=lambda p: p.name):
                if not child.is_dir() or child.name.startswith("."):
                    continue
                try:
                    resolved_child = child.resolve()
                except OSError:
                    continue
                # Never walk into junctions/symlinks outside the data root.
                if resolved_child.parent != resolved_root:
                    continue
                roots.append(resolved_child)
        response_subject = None

    all_items: list[dict[str, Any]] = []
    for root in roots:
        series_list = scan_subject(root)
        if not series_list:
            continue
        store = SubjectStore(root)
        for series in series_list:
            for image in series.images:
                frame_items = _review_queue_item_records(
                    root, store, series, image, repeat
                )
                if frame_items:
                    all_items.extend(frame_items)

    if series_filter:
        filtered_items = [
            item for item in all_items if item["series"] == series_filter
        ]
    else:
        filtered_items = all_items
    counts = {
        "all": len(filtered_items),
        "ai_drafts": sum(1 for item in filtered_items if item["ai"]),
        "manual_drafts": sum(1 for item in filtered_items if not item["ai"]),
        "missing_drafts": sum(
            1 for item in filtered_items if item["record_type"] == "missing"
        ),
        "frames": len(
            {
                (item["subject"], item["series"], item["frame"])
                for item in filtered_items
            }
        ),
    }
    if kind_filter == "ai":
        type_items = [item for item in filtered_items if item["ai"]]
    elif kind_filter == "manual":
        type_items = [item for item in filtered_items if not item["ai"]]
    elif kind_filter == "missing":
        type_items = [
            item for item in filtered_items if item["record_type"] == "missing"
        ]
    else:
        type_items = filtered_items
    total = len(type_items)
    page = type_items[offset : offset + limit]
    return {
        "subject": response_subject,
        "count": len(page),
        "offset": offset,
        "total": total,
        "truncated": offset + len(page) < total,
        "counts": counts,
        "items": page,
    }


def _export_summary_for_root(
    root: Path,
    *,
    series: str | None = None,
    frame_start: str | None = None,
    frame_end: str | None = None,
) -> dict[str, Any]:
    scoped = core_export._scope_series(
        root, series=series, frame_start=frame_start, frame_end=frame_end
    )
    session = Session(root)
    frame_counts = {
        "total": 0,
        "confirmed": 0,
        "partial": 0,
        "draft": 0,
        "none": 0,
        "with_drafts": 0,
        "with_ai_drafts": 0,
    }
    measurement_counts = {
        "total": 0,
        "confirmed": 0,
        "draft": 0,
        "ai_drafts": 0,
    }
    missing_counts = {
        "total": 0,
        "confirmed": 0,
        "draft": 0,
        "ai_drafts": 0,
    }
    for _series_entry, scoped_images, _scope_start, _scope_end in scoped:
        for image in scoped_images:
            frame_counts["total"] += 1
            if not session.store.is_annotated(image):
                frame_counts["none"] += 1
                continue
            frame = session.store.load_frame(image)
            status = frame_status(frame)
            frame_counts[status] += 1
            has_draft = False
            has_ai_draft = False
            for measurement in frame.vertebrae.values():
                measurement_counts["total"] += 1
                is_ai = str(measurement.source or "").lower().startswith("llm")
                if measurement.review_state == "draft":
                    measurement_counts["draft"] += 1
                    has_draft = True
                    if is_ai:
                        measurement_counts["ai_drafts"] += 1
                        has_ai_draft = True
                else:
                    measurement_counts["confirmed"] += 1
            for record in frame.missing.values():
                missing_counts["total"] += 1
                is_ai = str(record.source or "").lower().startswith("llm")
                if record.review_state == "draft":
                    missing_counts["draft"] += 1
                    has_draft = True
                    if is_ai:
                        missing_counts["ai_drafts"] += 1
                        has_ai_draft = True
                else:
                    missing_counts["confirmed"] += 1
            if has_draft:
                frame_counts["with_drafts"] += 1
            if has_ai_draft:
                frame_counts["with_ai_drafts"] += 1
    return {
        "subject": root.name,
        "frames": frame_counts,
        "measurements": measurement_counts,
        "missing": missing_counts,
        "drafts_total": measurement_counts["draft"] + missing_counts["draft"],
        "ai_drafts_total": (
            measurement_counts["ai_drafts"] + missing_counts["ai_drafts"]
        ),
    }


def _export_summary_payload(
    state: ApiState, query: dict[str, list[str]]
) -> dict[str, Any]:
    subject = _query_value(query, "subject", required=True)
    series, frame_start, frame_end = _export_scope_from_query(query)
    root = mcp_ops.resolve_subject(subject, state.data_root)
    try:
        payload = _export_summary_for_root(
            root, series=series, frame_start=frame_start, frame_end=frame_end
        )
    except ValueError as exc:
        raise ApiError(400, "导出范围无效", str(exc)) from exc
    except FileNotFoundError as exc:
        raise ApiError(404, "导出目标不存在", str(exc)) from exc
    scope = {
        key: value
        for key, value in (
            ("series", series),
            ("frame_start", frame_start),
            ("frame_end", frame_end),
        )
        if value is not None
    }
    if scope:
        payload["scope"] = scope
    return payload


def _collect_report_notes(root: Path) -> list[dict[str, str]]:
    rows: list[dict[str, str]] = []
    session = Session(root)
    for series in scan_subject(root):
        for image in series.images:
            if not session.store.is_annotated(image):
                continue
            frame = session.store.load_frame(image)
            for vertebra, record in frame.missing.items():
                note = str(record.note or "").strip()
                if note:
                    rows.append(
                        {
                            "series": series.name,
                            "frame": image.name,
                            "vertebra": vertebra,
                            "kind": "缺失记录",
                            "review_state": record.review_state,
                            "note": note,
                        }
                    )
            for vertebra, measurement in frame.vertebrae.items():
                note = str(measurement.missing_note or "").strip()
                if note:
                    rows.append(
                        {
                            "series": series.name,
                            "frame": image.name,
                            "vertebra": vertebra,
                            "kind": "测量备注",
                            "review_state": measurement.review_state,
                            "note": note,
                        }
                    )
    return rows


def _qc_report_number(value: Any, digits: int = 2) -> str:
    if value is None:
        return "—"
    try:
        number = float(value)
    except (TypeError, ValueError):
        return html.escape(str(value), quote=True)
    if not (number == number and abs(number) != float("inf")):
        return html.escape(str(value), quote=True)
    return f"{number:.{digits}f}"


def _qc_report_response(
    state: ApiState, query: dict[str, list[str]]
) -> tuple[bytes, str]:
    subject = _query_value(query, "subject", required=True)
    root = mcp_ops.resolve_subject(subject, state.data_root)
    summary = _export_summary_for_root(root)
    settings = qc_settings.get_settings(root)
    all_issues = scan_subject_qc(
        root, **qc_settings.threshold_kwargs(settings["thresholds"])
    )
    issues = qc_settings.filter_issues(all_issues, settings["ignored"])
    ignored_count = len(all_issues) - len(issues)
    repeatability = aggregate_repeatability(root)
    notes = _collect_report_notes(root)
    generated_at = datetime.now().strftime("%Y-%m-%d %H:%M:%S")

    def esc(value: Any) -> str:
        return html.escape("" if value is None else str(value), quote=True)

    frames = summary["frames"]
    measurements = summary["measurements"]
    missing = summary["missing"]
    kind_counts: dict[str, int] = {}
    for issue in issues:
        kind_counts[issue.kind] = kind_counts.get(issue.kind, 0) + 1

    kind_items = "".join(
        f"<span class=\"badge\">{esc(kind)}: {count}</span>"
        for kind, count in sorted(kind_counts.items())
    ) or "<span class=\"muted\">无</span>"
    qc_rows = "".join(
        "<tr>"
        f"<td>{esc(issue.series)}</td>"
        f"<td>{esc(issue.frame)}</td>"
        f"<td>{esc(issue.vertebra)}</td>"
        f"<td>{esc(issue.kind)}</td>"
        f"<td class=\"num\">{_qc_report_number(issue.value, 2)}</td>"
        f"<td>{esc(issue.reference)}</td>"
        f"<td>{esc(issue.message)}</td>"
        "</tr>"
        for issue in issues
    )
    if qc_rows:
        qc_table = (
            "<table><thead><tr>"
            "<th>序列</th><th>帧</th><th>椎体</th><th>类型</th>"
            "<th>值</th><th>参考</th><th>说明</th>"
            "</tr></thead>"
            f"<tbody>{qc_rows}</tbody></table>"
        )
    else:
        qc_table = "<p class=\"muted\">未发现可疑记录。</p>"

    repeat_summary = repeatability["summary"]
    by_vertebra = repeatability["by_vertebra"]
    repeat_summary_rows = "".join(
        f"<tr><th>{esc(label)}</th><td>{esc(value)}</td></tr>"
        for label, value in [
            ("涉及帧数", repeat_summary["frames"]),
            ("盲标副本数", repeat_summary["repeats"]),
            ("可比对配对数", repeat_summary["pairs"]),
            ("重复中缺失", repeat_summary["missing_in_repeat"]),
            ("主标注中缺失", repeat_summary["missing_in_primary"]),
            ("方向符号不符", repeat_summary["sign_mismatch"]),
            ("距离均值 (px)", _qc_report_number(repeat_summary["distance"]["mean"])),
            ("距离最大 (px)", _qc_report_number(repeat_summary["distance"]["max"])),
            ("角度差均值 (°)", _qc_report_number(repeat_summary["angle"]["mean"])),
            ("角度差最大 (°)", _qc_report_number(repeat_summary["angle"]["max"])),
            ("面积比均值", _qc_report_number(repeat_summary["area_ratio"]["mean"], 3)),
        ]
    )
    vertebra_rows = "".join(
        "<tr>"
        f"<td>{esc(vertebra)}</td>"
        f"<td class=\"num\">{esc(by_vertebra.get(vertebra, {}).get('pairs', 0))}</td>"
        f"<td class=\"num\">{esc(by_vertebra.get(vertebra, {}).get('sign_mismatch', 0))}</td>"
        f"<td class=\"num\">{_qc_report_number(by_vertebra.get(vertebra, {}).get('distance', {}).get('mean'))}</td>"
        f"<td class=\"num\">{_qc_report_number(by_vertebra.get(vertebra, {}).get('distance', {}).get('std'))}</td>"
        f"<td class=\"num\">{_qc_report_number(by_vertebra.get(vertebra, {}).get('angle', {}).get('mean'))}</td>"
        f"<td class=\"num\">{_qc_report_number(by_vertebra.get(vertebra, {}).get('angle', {}).get('max'))}</td>"
        f"<td class=\"num\">{_qc_report_number(by_vertebra.get(vertebra, {}).get('area_ratio', {}).get('mean'), 3)}</td>"
        "</tr>"
        for vertebra in VERTEBRAE
    )

    note_rows = "".join(
        "<tr>"
        f"<td>{esc(row['series'])}</td>"
        f"<td>{esc(row['frame'])}</td>"
        f"<td>{esc(row['vertebra'])}</td>"
        f"<td>{esc(row['kind'])}</td>"
        f"<td>{esc(row['review_state'])}</td>"
        f"<td>{esc(row['note'])}</td>"
        "</tr>"
        for row in notes
    )
    notes_section = ""
    if notes:
        notes_section = (
            "<section class=\"card\"><h2>备注记录</h2>"
            "<table><thead><tr>"
            "<th>序列</th><th>帧</th><th>椎体</th><th>类型</th>"
            "<th>状态</th><th>备注</th>"
            "</tr></thead>"
            f"<tbody>{note_rows}</tbody></table></section>"
        )

    ignored_note = (
        f"<p class=\"muted\">已按保存的 QC 规则忽略 {ignored_count} 条。</p>"
        if ignored_count > 0
        else ""
    )
    title = f"LumbarLabel 质控报告 · {root.name}"
    html_text = f"""<!doctype html>
<html lang="zh-CN">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1">
<title>{esc(title)}</title>
<style>
:root {{ color-scheme: light; }}
* {{ box-sizing: border-box; }}
body {{
  margin: 0; padding: 28px; background: #f8fafc; color: #1f2937;
  font-family: -apple-system, BlinkMacSystemFont, "Segoe UI", "Microsoft YaHei", sans-serif;
  line-height: 1.55;
}}
main {{ max-width: 1120px; margin: 0 auto; }}
header {{ margin-bottom: 20px; }}
h1 {{ font-size: 24px; margin: 0 0 10px; color: #0f172a; }}
h2 {{ font-size: 17px; margin: 0 0 12px; color: #0f172a; }}
.meta {{ display: grid; grid-template-columns: repeat(auto-fit, minmax(260px, 1fr)); gap: 6px 20px; color: #475569; font-size: 13px; }}
.card {{ background: #fff; border: 1px solid #e2e8f0; border-radius: 10px; padding: 18px 20px; margin: 16px 0; box-shadow: 0 1px 2px rgba(15, 23, 42, 0.04); }}
.stats {{ display: grid; grid-template-columns: repeat(auto-fit, minmax(140px, 1fr)); gap: 10px; margin-bottom: 14px; }}
.stat {{ border: 1px solid #e2e8f0; border-radius: 8px; padding: 10px 12px; background: #f8fafc; }}
.stat .label {{ font-size: 12px; color: #64748b; }}
.stat .value {{ font-size: 20px; font-weight: 650; color: #0f172a; }}
table {{ width: 100%; border-collapse: collapse; font-size: 13px; margin-top: 8px; }}
th, td {{ border: 1px solid #e2e8f0; padding: 7px 9px; text-align: left; vertical-align: top; }}
th {{ background: #f1f5f9; font-weight: 600; }}
tbody tr:nth-child(even) {{ background: #f8fafc; }}
.num {{ text-align: right; white-space: nowrap; font-variant-numeric: tabular-nums; }}
.badges {{ display: flex; flex-wrap: wrap; gap: 8px; margin: 8px 0 10px; }}
.badge {{ display: inline-block; padding: 3px 9px; border-radius: 999px; background: #eef2ff; color: #3730a3; font-size: 12px; }}
.muted {{ color: #64748b; }}
.footnote {{ color: #64748b; font-size: 12px; margin-top: 18px; }}
@media print {{
  body {{ background: #fff; padding: 0; }}
  main {{ max-width: none; }}
  .card {{ box-shadow: none; break-inside: avoid; }}
}}
</style>
</head>
<body>
<main>
<header>
<h1>{esc(title)}</h1>
<div class="meta">
<span>生成时间：{esc(generated_at)}</span>
<span>数据根：{esc(state.data_root)}</span>
<span>对象：{esc(root.name)}</span>
</div>
</header>
<section class="card">
<h2>帧统计</h2>
<div class="stats">
<div class="stat"><div class="label">总帧数</div><div class="value">{frames['total']}</div></div>
<div class="stat"><div class="label">已确认</div><div class="value">{frames['confirmed']}</div></div>
<div class="stat"><div class="label">部分标注</div><div class="value">{frames['partial']}</div></div>
<div class="stat"><div class="label">草稿</div><div class="value">{frames['draft']}</div></div>
<div class="stat"><div class="label">未标注</div><div class="value">{frames['none']}</div></div>
<div class="stat"><div class="label">含 AI 草稿帧</div><div class="value">{frames['with_ai_drafts']}</div></div>
</div>
<table><thead><tr><th>记录类型</th><th>总数</th><th>已确认</th><th>草稿</th><th>AI 草稿</th></tr></thead>
<tbody>
<tr><td>测量</td><td class="num">{measurements['total']}</td><td class="num">{measurements['confirmed']}</td><td class="num">{measurements['draft']}</td><td class="num">{measurements['ai_drafts']}</td></tr>
<tr><td>缺失记录</td><td class="num">{missing['total']}</td><td class="num">{missing['confirmed']}</td><td class="num">{missing['draft']}</td><td class="num">{missing['ai_drafts']}</td></tr>
</tbody></table>
</section>
<section class="card">
<h2>QC 可疑记录</h2>
<p>共 {len(issues)} 条可疑记录。</p>
{ignored_note}<div class="badges">按类型：{kind_items}</div>
{qc_table}
</section>
<section class="card">
<h2>盲标重复性</h2>
<table><tbody>{repeat_summary_rows}</tbody></table>
<h2 style="margin-top:18px">按椎体汇总</h2>
<table><thead><tr><th>椎体</th><th>配对数</th><th>符号不符</th><th>距离均值 (px)</th><th>距离标准差</th><th>角度差均值 (°)</th><th>角度差最大 (°)</th><th>面积比均值</th></tr></thead>
<tbody>{vertebra_rows}</tbody></table>
</section>
{notes_section}
<p class="footnote">说明：本报告仅统计主标注（frames）的帧与记录状态、QC 可疑记录及盲标重复性对比；不包含盲标副本写入导出，也不会修改任何标注或影像文件。</p>
</main>
</body>
</html>
"""
    filename = export_history.export_filename(root.name, "qc_report")
    try:
        export_history.append_entry(
            subject=root.name,
            format="qc_report",
            filename=filename,
            confirmed_only=False,
        )
    except Exception:
        pass
    return html_text.encode("utf-8"), filename


def _export_response(
    state: ApiState, query: dict[str, list[str]]
) -> tuple[bytes, str]:
    subject = _query_value(query, "subject", required=True)
    format_name = _query_value(
        query, "format", required=False, default="all"
    )
    if format_name not in {"csv", "labelme", "branches", "all"}:
        raise ApiError(
            400,
            f"invalid format: {format_name!r}",
            "available: csv, labelme, branches, all",
        )
    confirmed_only = bool(
        _query_bool(query, "confirmed_only", default=False)
    )
    series, frame_start, frame_end = _export_scope_from_query(query)
    root = mcp_ops.resolve_subject(subject, state.data_root)
    temp_parent = Path(tempfile.mkdtemp(prefix="lumbarlabel_export_"))
    try:
        out_dir = temp_parent / "export"
        out_dir.mkdir(parents=True, exist_ok=True)
        try:
            if format_name == "csv":
                core_export.export_csv(
                    root,
                    out_dir,
                    confirmed_only=confirmed_only,
                    series=series,
                    frame_start=frame_start,
                    frame_end=frame_end,
                )
            elif format_name == "labelme":
                core_export.export_labelme(
                    root,
                    out_dir,
                    confirmed_only=confirmed_only,
                    series=series,
                    frame_start=frame_start,
                    frame_end=frame_end,
                )
            elif format_name == "branches":
                core_export.export_branch_csv(
                    root,
                    out_dir,
                    confirmed_only=confirmed_only,
                    series=series,
                    frame_start=frame_start,
                    frame_end=frame_end,
                )
            else:
                core_export.export_all(
                    root,
                    out_dir,
                    confirmed_only=confirmed_only,
                    series=series,
                    frame_start=frame_start,
                    frame_end=frame_end,
                )
        except ValueError as exc:
            raise ApiError(400, "导出范围无效", str(exc)) from exc
        except FileNotFoundError as exc:
            raise ApiError(404, "导出目标不存在", str(exc)) from exc
        buffer = io.BytesIO()
        with zipfile.ZipFile(buffer, "w", zipfile.ZIP_DEFLATED) as archive:
            for path in sorted(out_dir.rglob("*")):
                if path.is_file():
                    archive.write(
                        path, path.relative_to(out_dir).as_posix()
                    )
        filename = export_history.export_filename(
            root.name, format_name, confirmed_only
        )
        try:
            export_history.append_entry(
                subject=root.name,
                format=format_name,
                filename=filename,
                confirmed_only=confirmed_only,
                series=series,
                frame_start=frame_start,
                frame_end=frame_end,
            )
        except Exception:
            pass
        return buffer.getvalue(), filename
    finally:
        shutil.rmtree(temp_parent, ignore_errors=True)


def _export_history_payload(
    state: ApiState, query: dict[str, list[str]]
) -> dict[str, Any]:
    subject = _query_value(query, "subject", required=False, default=None)
    limit = _query_int(query, "limit", default=20)
    if limit is None:
        limit = 20
    if int(limit) < 1 or int(limit) > 100:
        raise ApiError(
            400,
            "query parameter 'limit' must be between 1 and 100",
            f"got limit={limit}",
        )
    limit = int(limit)
    entries = export_history.list_entries(subject=subject, limit=limit)
    total = len(
        export_history.list_entries(
            subject=subject, limit=export_history.MAX_ENTRIES
        )
    )
    return {"entries": entries, "total": total}


def _repeats_payload(
    state: ApiState, query: dict[str, list[str]]
) -> dict[str, Any]:
    subject = _query_value(query, "subject", required=True)
    series = _query_value(query, "series", required=True)
    frame = _query_value(query, "frame", required=True)
    root = mcp_ops.resolve_subject(subject, state.data_root)
    entry = mcp_ops._resolve_series(root, series)
    image_path = mcp_ops._resolve_frame(entry, frame)
    session = Session(root)
    return {
        "subject": root.name,
        "series": entry.name,
        "frame": image_path.name,
        "repeat_ids": session.store.list_subject_repeats(),
    }


def _repeat_compare_payload(
    state: ApiState, query: dict[str, list[str]]
) -> dict[str, Any]:
    subject = _query_value(query, "subject", required=True)
    series = _query_value(query, "series", required=True)
    frame = _query_value(query, "frame", required=True)
    repeat = _parse_repeat(
        _query_value(query, "repeat", required=True),
        "query parameter 'repeat'",
    )
    if not repeat:
        raise ApiError(
            400,
            "query parameter 'repeat' must not be empty",
            "repeat id is empty after normalization",
        )
    allow_empty = bool(_query_bool(query, "allow_empty", default=False))
    root = mcp_ops.resolve_subject(subject, state.data_root)
    entry = mcp_ops._resolve_series(root, series)
    image_path = mcp_ops._resolve_frame(entry, frame)
    session = Session(root)
    subject_repeat_ids = session.store.list_subject_repeats()
    if repeat not in subject_repeat_ids and not allow_empty:
        raise ApiError(
            404,
            f"repeat not found: {repeat}",
            f"available repeat_ids: {subject_repeat_ids}",
        )
    with Image.open(image_path) as image:
        width, height = image.size
    primary = session.store.load_frame(image_path, width, height)
    repeat_path = session.store.repeat_path(image_path, repeat)
    repeated = (
        session.store.load_repeat(image_path, repeat, width, height)
        if repeat_path.exists()
        else FrameAnnotation(
            image=session.store.rel(image_path),
            width=width,
            height=height,
        )
    )
    return compare_frames(primary, repeated)


def _repeat_aggregate_payload(
    state: ApiState, query: dict[str, list[str]]
) -> dict[str, Any]:
    subject = _query_value(query, "subject", required=True)
    root = mcp_ops.resolve_subject(subject, state.data_root)
    return aggregate_repeatability(root)
