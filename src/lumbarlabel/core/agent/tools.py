"""Tool schemas, policy sets and compact result formatting for agent tool calls."""
from __future__ import annotations

from typing import Any

from ..models import VERTEBRAE

def _tool(
    name: str,
    description: str,
    properties: dict[str, Any] | None = None,
    required: list[str] | None = None,
) -> dict[str, Any]:
    schema: dict[str, Any] = {
        "type": "object",
        "properties": properties or {},
        "additionalProperties": False,
    }
    if required:
        schema["required"] = required
    return {
        "type": "function",
        "function": {"name": name, "description": description, "parameters": schema},
    }


_CANDIDATE_PROPS: dict[str, Any] = {
    "vertebra": {"type": "string", "enum": list(VERTEBRAE)},
    "cx": {"type": "number", "description": "standard mode only: target centroid x"},
    "cy": {"type": "number", "description": "standard mode only: target centroid y"},
    "lam": {"type": "number", "description": "standard mode only: linear scale vs template"},
    "phi_deg": {
        "type": "number",
        "description": "standard mode only: rotation relative to template; never pass together with endplate_angle_deg",
    },
    "endplate_angle_deg": {
        "type": "number",
        "description": "alternative to phi_deg for bbox/quad; never pass together with phi_deg",
    },
    "sign": {"type": "integer", "enum": [1, -1]},
    "template_version": {"type": "integer"},
    "template_source": {"type": "string"},
    "bbox": {
        "type": "array",
        "items": {"type": "number"},
        "minItems": 4,
        "maxItems": 4,
        "description": "bbox mode only [x0,y0,x1,y1]; do not mix with quad/endplate_points/cx/cy",
    },
    "quad": {
        "type": "array",
        "items": {"type": "array", "items": {"type": "number"}},
        "description": "quad mode only; do not mix with bbox/endplate_points/cx/cy",
    },
    "endplate_points": {
        "type": "array",
        "items": {"type": "array", "items": {"type": "number"}},
        "description": "endplate_points mode only; do not mix with cx/cy/lam/phi_deg or bbox",
    },
}

_TOOL_DEFS: dict[str, dict[str, Any]] = {
    "get_annotation_guide": _tool(
        "get_annotation_guide",
        "Read the full anatomy, coordinate and visual annotation checklist before annotating.",
    ),
    "get_frame_context": _tool(
        "get_frame_context",
        "Read current frame size, status, existing annotations/missing, templates and nearby annotated frames.",
    ),
    "list_templates": _tool(
        "list_templates",
        "List template variants for this subject, optionally filtered to one vertebra.",
        {"vertebra": {"type": "string", "enum": list(VERTEBRAE)}},
    ),
    "get_qc_issues": _tool(
        "get_qc_issues",
        "Read QC suspicious-annotation issues for the subject (read-only).",
        {"limit": {"type": "integer", "minimum": 1, "maximum": 100}},
    ),
    "render_template": _tool(
        "render_template",
        "Render one template contour preview as an image.",
        {
            "vertebra": {"type": "string", "enum": list(VERTEBRAE)},
            "version": {"type": "integer"},
            "source": {"type": "string"},
        },
        ["vertebra"],
    ),
    "render_frame": _tool(
        "render_frame",
        "Render enhanced whole frame with optional grid and candidate overlays. Returns image + metadata.",
        {
            "candidates": {
                "type": "array",
                "items": {
                    "type": "object",
                    "properties": _CANDIDATE_PROPS,
                    "required": ["vertebra"],
                },
                "description": "candidate objects; each item must include vertebra and one complete candidate mode",
            },
            "show_existing": {"type": "boolean"},
            "grid": {"type": "boolean"},
            "enhance": {"type": "boolean"},
            "denoise": {"type": "boolean"},
            "temporal_window": {"type": "integer", "minimum": 0, "maximum": 30},
            "invert": {"type": "boolean"},
            "crop_bbox": {"type": "array", "items": {"type": "number"}, "minItems": 4, "maxItems": 4},
            "zoom": {"type": "number"},
            "max_size": {"type": "integer", "minimum": 300, "maximum": 1200},
            "grid_step": {"type": "number"},
            "title": {"type": "string"},
            "auto_crop": {"type": "boolean"},
        },
    ),
    "render_vertebra": _tool(
        "render_vertebra",
        "Render single-vertebra visual workbench (template + zoomed crop + candidate contour/grid). Returns image + metadata.",
        {
            "vertebra": {"type": "string", "enum": list(VERTEBRAE)},
            "candidate": {"type": "object", "properties": _CANDIDATE_PROPS},
            "template_version": {"type": "integer"},
            "template_source": {"type": "string"},
            "zoom": {"type": "number"},
            "grid_step": {"type": "number"},
            "show_existing": {"type": "boolean"},
            "denoise": {"type": "boolean"},
            "temporal_window": {"type": "integer", "minimum": 0, "maximum": 30},
            "focus_endplate": {"type": "boolean"},
        },
        ["vertebra"],
    ),
    "render_grid": _tool(
        "render_grid",
        "Render labeled coarse-to-fine coordinate grid over the frame or bbox. Returns image + cells.",
        {
            "bbox": {"type": "array", "items": {"type": "number"}, "minItems": 4, "maxItems": 4},
            "rows": {"type": "integer", "minimum": 1, "maximum": 12},
            "cols": {"type": "integer", "minimum": 1, "maximum": 12},
            "max_size": {"type": "integer", "minimum": 300, "maximum": 1200},
            "denoise": {"type": "boolean"},
            "temporal_window": {"type": "integer", "minimum": 0, "maximum": 30},
            "title": {"type": "string"},
        },
    ),
    "render_landmarks": _tool(
        "render_landmarks",
        "Render labeled point markers (e.g. S1..L1 centers) to verify level order. Blind-safe, no writes.",
        {
            "landmarks": {
                "type": "array",
                "items": {
                    "type": "object",
                    "properties": {
                        "label": {"type": "string"},
                        "x": {"type": "number"},
                        "y": {"type": "number"},
                    },
                    "required": ["x", "y"],
                },
            },
            "bbox": {"type": "array", "items": {"type": "number"}, "minItems": 4, "maxItems": 4},
            "zoom": {"type": "number"},
            "grid": {"type": "boolean"},
            "grid_step": {"type": "number"},
            "max_size": {"type": "integer", "minimum": 300, "maximum": 1200},
            "denoise": {"type": "boolean"},
            "temporal_window": {"type": "integer", "minimum": 0, "maximum": 30},
        },
        ["landmarks"],
    ),
    "adjust_candidate": _tool(
        "adjust_candidate",
        "Relatively adjust a standard candidate: cx+=dx, cy+=dy, lam*=scale_factor, phi_deg+=rotate_deg. No write.",
        {
            "candidate": {"type": "object", "properties": _CANDIDATE_PROPS},
            "dx": {"type": "number"},
            "dy": {"type": "number"},
            "scale_factor": {"type": "number"},
            "rotate_deg": {"type": "number"},
        },
        ["candidate"],
    ),
    "propose_chain_from_seed": _tool(
        "propose_chain_from_seed",
        "Propose rough initial placements for all levels from one seed vertebra using template atlas geometry. No write.",
        {
            "vertebra": {"type": "string", "enum": list(VERTEBRAE)},
            "candidate": {"type": "object", "properties": _CANDIDATE_PROPS},
            "cx": {"type": "number"},
            "cy": {"type": "number"},
            "lam": {"type": "number"},
            "phi_deg": {"type": "number"},
            "sign": {"type": "integer", "enum": [1, -1]},
            "template_version": {"type": "integer"},
            "template_source": {"type": "string"},
        },
        ["vertebra"],
    ),
    "propose_chain_from_seeds": _tool(
        "propose_chain_from_seeds",
        "Propose rough placements from >=2 seed candidate objects using similarity fit. Read-only, blind-safe; always verify visually.",
        {
            "seeds": {
                "type": "array",
                "items": {"type": "object"},
                "minItems": 2,
                "maxItems": 6,
            },
            "template_version": {"type": "integer"},
            "template_source": {"type": "string"},
        },
        ["seeds"],
    ),
    "track_from_previous": _tool(
        "track_from_previous",
        "Propose initial candidates for this frame by local similarity tracking from the nearest annotated neighbor frames. Read-only, never writes; unavailable in blind/repeat scope. Check trusted/low_confidence/untracked and re-render before saving.",
        {
            "vertebrae": {
                "type": "array",
                "items": {"type": "string", "enum": list(VERTEBRAE)},
            },
            "max_lookback": {"type": "integer", "minimum": 1, "maximum": 60},
        },
    ),
    "save_draft": _tool(
        "save_draft",
        "Save ONE candidate as a draft (review_state=draft, source=llm). Confirmed records are protected. Candidate modes: standard cx/cy/lam/phi_deg; bbox(+endplate_angle_deg); quad; endplate_points. Never mix modes. Call at most once per vertebra per run; after success reply with a short final message.",
        dict(_CANDIDATE_PROPS),
        ["vertebra"],
    ),
    "save_drafts": _tool(
        "save_drafts",
        "Save several candidates as drafts in one atomic frame write. Each candidate uses one of standard/bbox/quad/endplate_points; confirmed records are protected.",
        {
            "candidates": {
                "type": "array",
                "items": {
                    "type": "object",
                    "properties": _CANDIDATE_PROPS,
                    "required": ["vertebra"],
                },
                "minItems": 1,
                "maxItems": 6,
            }
        },
        ["candidates"],
    ),
    "mark_missing": _tool(
        "mark_missing",
        "Mark one vertebra as missing/not visible as a draft. Use for out_of_view, occluded, blurred, endplate_not_visible, template_fail, other. Call at most once per vertebra; after success reply with a short final message.",
        {
            "vertebra": {"type": "string", "enum": list(VERTEBRAE)},
            "reason": {
                "type": "string",
                "enum": [
                    "out_of_view",
                    "occluded",
                    "blurred",
                    "endplate_not_visible",
                    "template_fail",
                    "other",
                ],
            },
            "note": {"type": "string"},
        },
        ["vertebra"],
    ),
}

_REVIEW_TOOLS = {
    "get_annotation_guide",
    "get_frame_context",
    "list_templates",
    "get_qc_issues",
}

_READ_ONLY_TOOLS = {
    "get_annotation_guide",
    "get_frame_context",
    "list_templates",
    "get_qc_issues",
    "render_template",
    "render_frame",
    "render_vertebra",
    "render_grid",
    "render_landmarks",
    "adjust_candidate",
    "propose_chain_from_seed",
    "propose_chain_from_seeds",
    "track_from_previous",
}
_WRITE_TOOLS = {"save_draft", "save_drafts", "mark_missing"}

_TOOL_TITLES = {
    "get_annotation_guide": "读取标注指南",
    "get_frame_context": "读取帧上下文",
    "list_templates": "查看模板",
    "get_qc_issues": "读取 QC 提示",
    "render_template": "渲染模板",
    "render_frame": "渲染帧",
    "render_vertebra": "渲染候选",
    "render_grid": "渲染网格",
    "render_landmarks": "校验层级点位",
    "adjust_candidate": "调整候选",
    "propose_chain_from_seed": "生成链式初值",
    "propose_chain_from_seeds": "生成链式初值",
    "track_from_previous": "跟踪上一帧初值",
    "save_draft": "保存草稿",
    "save_drafts": "保存草稿",
    "mark_missing": "标记缺失",
}

_STRIP_META_KEYS = {"path", "contour", "subject_path"}


def _compact_meta(value: Any) -> Any:
    if isinstance(value, dict):
        return {
            key: _compact_meta(item)
            for key, item in value.items()
            if key not in _STRIP_META_KEYS
        }
    if isinstance(value, list):
        return [_compact_meta(item) for item in value]
    return value


def _tool_event_detail(name: str, args: dict[str, Any]) -> str:
    if name == "render_vertebra":
        return str(args.get("vertebra") or "")
    if name == "mark_missing":
        reason = str(args.get("reason") or "")
        return " · ".join(part for part in (str(args.get("vertebra") or ""), reason) if part)
    if name == "save_draft":
        return str(args.get("vertebra") or "")
    if name == "save_drafts":
        items = args.get("candidates")
        if isinstance(items, list):
            labels = [
                str(item.get("vertebra"))
                for item in items
                if isinstance(item, dict) and item.get("vertebra")
            ]
            return "、".join(labels)
        return ""
    if name == "list_templates":
        return str(args.get("vertebra") or "")
    if name in {"render_frame", "render_grid", "get_frame_context", "get_qc_issues"}:
        return ""
    if name == "adjust_candidate":
        cand = args.get("candidate") if isinstance(args.get("candidate"), dict) else {}
        return str(cand.get("vertebra") or "")
    if name == "propose_chain_from_seed":
        return str(args.get("vertebra") or "")
    if name == "track_from_previous":
        levels = args.get("vertebrae")
        return "、".join(str(level) for level in levels) if isinstance(levels, list) else ""
    return ""
