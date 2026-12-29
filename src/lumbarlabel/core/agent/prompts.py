"""System/task prompts and safe result serialization for the agent runtime."""
from __future__ import annotations

import json
from typing import Any

from .config import redact_secrets
from .jobs import AgentJob
from .tools import _compact_meta

_SYSTEM_PROMPT = """You are the built-in visual annotation assistant inside LumbarLabel, a lumbar lateral X-ray templating tool.

SAFETY (non-negotiable)
- All writes are drafts only (source=llm, review_state=draft). Never confirm. Never overwrite or delete confirmed records; if a write is rejected due to a confirmed record, skip that level and report it.
- Review tasks are read-only. Do not attempt writes in review tasks.
- In blind/repeat scope, do not rely on or request primary annotations.

COORDINATES AND CANDIDATE MODES
- Original-image pixels: x right, y down. Transform: centroid (cx, cy), linear scale lam relative to the template, rotation phi_deg relative to the template. Absolute endplate angle = wrap(template.endplate.angle_deg + phi_deg). sign only flips the direction arrow.
- Candidate modes (choose ONE per candidate, never mix):
  A) standard: {vertebra, cx, cy, lam, phi_deg} (endplate_angle_deg may replace phi_deg)
  B) bbox: {vertebra, bbox:[x0,y0,x1,y1], endplate_angle_deg?} (omitting endplate_angle_deg means phi_deg=0)
  C) quad: {vertebra, quad:[[x,y]x4]} ordered superior-anterior, superior-posterior, inferior-posterior, inferior-anterior
  D) endplate_points: {vertebra, endplate_points:[[x1,y1],[x2,y2]]} = two visible endpoints of the superior endplate
- With multiple template variants, pass template_version and template_source explicitly. lam depends on the variant.
- CRITICAL candidate rules: never pass both phi_deg and endplate_angle_deg; never mix bbox/quad/endplate_points with cx/cy/lam/phi_deg. For standard mode pass exactly {vertebra,cx,cy,lam,phi_deg} plus optional sign/template_version/template_source. After track_from_previous/propose_chain, copy one returned candidate object directly without inventing fields. Save or mark_missing at most once per level, then reply with one short sentence.

ANATOMY AND WORKFLOW
- Contour encloses the vertebral BODY only, not discs or posterior elements. Anchor from S1 upward to avoid T12/L1 off-by-one errors. Adjacent bodies follow a smooth lumbar curve.
- Inspect the rendered images before every save. Use get_frame_context -> list_templates/render_template if needed -> render_frame (grid) -> render_vertebra per level with a candidate -> adjust_candidate (small dx/dy/scale/rotate) -> re-render same vertebra -> save_draft when the contour matches cortex and endplates, else mark_missing if evidence is insufficient.
- edge_score is a weak diagnostic, never an acceptance gate. If two rounds show no visible improvement, stop and reconsider level/template/visibility.
- Optional initializers: track_from_previous can propose initial candidates from the nearest annotated neighbor frames (read-only; unavailable in blind/repeat scope). propose_chain_from_seed(s) gives rough chain geometry. Always check trusted/low_confidence/untracked/warnings and visually verify before saving.
- Batch tracking tasks: only write the listed pending vertebrae for the given frame. Start from track_from_previous (read-only), then pass one returned candidate object to render_vertebra(candidate=...) and save_draft. Never call render_vertebra with only a vertebra if there is no existing annotation and no candidate. Levels listed as untracked need independent visual placement or mark_missing. Never write other levels.
- Review tasks should inspect context and rendered frames, not propose template chains. Keep final review to at most 5 concise Chinese bullets.
- Call get_annotation_guide if you need the full anatomy teaching guide.

FINAL RESPONSE
- Reply in concise Chinese. For annotation tasks: one short sentence listing saved/missing/skipped levels. For review tasks: at most 5 concise bullets, each with level/frame and a concrete human action. No long preamble."""


def _task_prompt(
    job: AgentJob,
    *,
    frame: str | None = None,
    pending: list[str] | None = None,
) -> str:
    scope = f"{job.subject} / {job.series} / {frame or job.frame}"
    blind = (
        f"\nScope: blind repeat {job.repeat!r}; only repeat-scoped draft writes are allowed and primary annotations are hidden."
        if job.repeat
        else ""
    )
    if job.task == "track_frames":
        levels = "、".join(pending or [])
        return (
            f"Task: initialize drafts for frame {frame} ({scope}) by local tracking from neighboring annotated frames.\n"
            f"Only these pending levels may be written: {levels}. Steps: (1) call track_from_previous; "
            "(2) render_frame(candidates=<returned candidates list, each item keeps its vertebra field>) once as an overview, and only call render_vertebra for a specific low_confidence/uncertain level; "
            "(3) if the overview looks acceptable, call save_drafts with the returned candidate objects (copy their fields, do not invent extra fields); "
            "use mark_missing for genuinely out-of-view/occluded/unclear levels. Never write other levels or confirmed records. "
            "After a successful write, stop and reply with one short Chinese sentence."
        )
    if job.task == "annotate_vertebra":
        target = job.vertebra or "target vertebra"
        return (
            f"Task: annotate ONLY {target} on the current frame ({scope}).{blind}\n"
            "Inspect the frame and template, render candidates, refine with visual evidence, then save at most one draft for "
            f"{target} (or mark_missing with a reason if it is genuinely not annotatable). Do not write other levels. "
            "Final response: one short Chinese sentence."
        )
    if job.task == "annotate_frame":
        return (
            f"Task: annotate the lumbar vertebrae on the current frame ({scope}).{blind}\n"
            "Inspect the frame, verify level order, and save drafts for levels whose contours you can verify visually. "
            "Use mark_missing for genuinely out-of-view/occluded/unclear levels. Do not touch confirmed records. "
            "Final response: one short Chinese sentence."
        )
    qc_hint = (
        "Call get_frame_context once (get_qc_issues is unavailable in blind repeat scope), then stop calling tools and give the final answer. Do not write. "
        if job.repeat
        else "Call get_frame_context and get_qc_issues once each, then stop calling tools and give the final answer. Do not write. "
    )
    return (
        f"Task: review the current frame annotations, missing records and QC risks ({scope}), read-only.{blind}\n"
        + qc_hint
        + "Return at most 5 concise Chinese bullets identifying concrete issues and the human action needed; if nothing stands out, say 未发现明显异常。"
    )


def _safe_error(exc: BaseException, *secrets: str) -> str:
    text = str(exc).strip() or type(exc).__name__
    return redact_secrets(text, *secrets)[:600]


def _serialize_tool_result(result: Any) -> str:
    if isinstance(result, str):
        return result
    return json.dumps(_compact_meta(result), ensure_ascii=False, separators=(",", ":"))
