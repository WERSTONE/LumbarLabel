"""Multi-turn blind visual annotation evaluation harness.

Two phases are deliberately separated so ground truth is never read before
predictions are locked:

1. ``run``: copies only images + templates into a clean subject root, runs a
   fixed multimodal model through a controlled MCP-like action loop, saves every
   image/metadata/tool call, and writes ``locked_predictions.json`` +
   ``lock_manifest.json``.  It never opens the reference annotation files.
2. ``evaluate``: reads locked run directories and *then* opens reference frame
   annotations from the real data root to compute metrics.

Example (blind run; repeat for baseline/improved and each frame):
  python scripts/llm_visual_multiturn_eval.py run \
      --condition baseline --frame f0233.jpg --model glm-4.1v-thinking-flash \
      --max-turns 26 --out-dir eval_runs/baseline_f0233

After all runs are locked:
  python scripts/llm_visual_multiturn_eval.py evaluate \
      --runs-root eval_runs --reference-root D:/lumber/data/raw
"""
from __future__ import annotations

import argparse
import ast
import base64
import hashlib
import io
import json
import os
import re
import shutil
import ssl
import subprocess
import sys
import tempfile
import time
import urllib.error
import urllib.request
from datetime import datetime
from pathlib import Path
from typing import Any

import numpy as np
from PIL import Image, ImageDraw

REPO = Path(__file__).resolve().parents[1]
SRC = REPO / "src"
if str(SRC) not in sys.path:
    sys.path.insert(0, str(SRC))

DEFAULT_BASELINE_COMMIT = "12e2d75"
DEFAULT_REAL_ROOT = Path("D:/lumber/data/raw")
DEFAULT_CLEAN_ROOT = (
    Path(tempfile.gettempdir()) / "lumbar_multiturn_blind" / "0001"
)
FIXED_TEMPLATE_VERSION = 1
FIXED_TEMPLATE_SOURCE = "高剂量X线/R01.jpg"
API_URL = "https://open.bigmodel.cn/api/paas/v4/chat/completions"

ACTION_PROTOCOL = """

============================================================
CONTROLLED ACTION LOOP (same for all prompt conditions)
============================================================
You interact through JSON actions, one action per turn. Return ONLY one JSON
object of the form {"action": "...", "args": {...}, "why": "short visible evidence"}.
Available actions (all existing annotations are hidden in this blind run):
- get_frame_context {}
- list_templates {}
- render_template_atlas {}
- render_template {"vertebra": "L1"}
- render_frame {"grid": true, "temporal_window": 8, "denoise": true,
                "candidates": [...], "auto_crop": false, "crop_bbox": [...],
                "zoom": null, "max_size": 1100}
- render_grid {"bbox": [x0,y0,x1,y1] | null, "rows": 4, "cols": 4,
               "temporal_window": null, "denoise": true, "max_size": 900}
- render_landmarks {"landmarks": [{"label":"S1","x":..,"y":..}, ...],
                    "bbox": null, "zoom": null, "denoise": true}
- render_vertebra {"vertebra":"L3", "candidate":{...}, "zoom":3,
                   "grid_step":15, "focus_endplate":false,
                   "temporal_window":8, "denoise":true}
- render_candidate_sweep {"vertebra":"L3", "candidate":{...},
                          "angle_offsets":[-15,0,15],
                          "scale_factors":[0.95,1.0,1.05]}
- adjust_candidate {"candidate":{...}, "dx":0, "dy":0,
                    "scale_factor":1.0, "rotate_deg":0}
- propose_chain_from_seed {"vertebra":"L3", "candidate":{...}}
- propose_chain_from_seeds {"seeds":[{...}, ...]}
- save_draft {"vertebra":"L3", ...one candidate style...}
- save_drafts {"candidates":[{...}, ...]}
- mark_missing {"vertebra":"S1", "reason":"blurred", "note":"..."}
- finish_annotation {"unsure": {"L1": "reason if any"}, "notes":"summary"}

Rules for this run:
- Use ONLY template_version=1 and template_source="高剂量X线/R01.jpg" (the harness
  fills these when omitted and rejects other variants).
- Candidate keys for save/render: {vertebra, cx/cy/lam/phi_deg | bbox | quad |
  endplate_points, sign?, template_version, template_source}. Never mix styles.
- apply blind rendering: show_existing is forced false; include_annotations false.
- Save only drafts. When done, call finish_annotation. Unresolved vertebrae may be
  explicitly marked missing or left unsaved and reported in unsure; do not invent.
- Do not output markdown fences around the JSON action.
"""


def sha256_bytes(data: bytes) -> str:
    return hashlib.sha256(data).hexdigest()


def sha256_file(path: Path) -> str:
    return sha256_bytes(path.read_bytes())


def json_safe(obj: Any) -> Any:
    if isinstance(obj, dict):
        return {str(k): json_safe(v) for k, v in obj.items()}
    if isinstance(obj, (list, tuple)):
        return [json_safe(v) for v in obj]
    if isinstance(obj, (np.floating, np.integer)):
        return float(obj) if isinstance(obj, np.floating) else int(obj)
    if isinstance(obj, Path):
        return str(obj)
    return obj


def _extract_assignment(source: str, name: str) -> str:
    tree = ast.parse(source)
    for node in tree.body:
        if isinstance(node, ast.Assign):
            for target in node.targets:
                if isinstance(target, ast.Name) and target.id == name:
                    value = ast.literal_eval(node.value)
                    if isinstance(value, str):
                        return value
    raise ValueError(f"could not extract {name}")


def load_guides(condition: str, baseline_commit: str) -> dict[str, str]:
    if condition == "baseline":
        def show(path: str) -> str:
            return subprocess.check_output(
                ["git", "-C", str(REPO), "show", f"{baseline_commit}:{path}"],
                text=True,
                encoding="utf-8",
            )
        instructions = _extract_assignment(
            show("src/lumbarlabel/mcp_server.py"), "instructions"
        )
        guide = _extract_assignment(
            show("src/lumbarlabel/core/mcp_ops.py"), "ANNOTATION_GUIDE"
        )
    elif condition == "improved":
        from lumbarlabel import mcp_server
        from lumbarlabel.core import mcp_ops

        instructions = mcp_server.instructions
        guide = mcp_ops.get_annotation_guide()
    else:
        raise ValueError(f"unknown condition: {condition}")
    return {
        "condition": condition,
        "instructions": instructions,
        "guide": guide,
        "instructions_sha": sha256_bytes(instructions.encode("utf-8")),
        "guide_sha": sha256_bytes(guide.encode("utf-8")),
    }


def prepare_clean_root(real_subject: Path, clean_root: Path) -> dict:
    """Copy only images and templates; never copy .anno/frames or repeats."""
    if clean_root.exists():
        shutil.rmtree(clean_root)
    clean_root.mkdir(parents=True, exist_ok=True)
    copied_images = 0
    for series_dir in sorted(real_subject.iterdir()):
        if not series_dir.is_dir() or series_dir.name == ".anno":
            continue
        target_dir = clean_root / series_dir.name
        target_dir.mkdir(parents=True, exist_ok=True)
        for image in sorted(series_dir.iterdir()):
            if image.is_file() and image.suffix.lower() in (
                ".jpg",
                ".jpeg",
                ".png",
                ".bmp",
                ".tif",
                ".tiff",
            ):
                shutil.copy2(image, target_dir / image.name)
                copied_images += 1
    source_templates = real_subject / ".anno" / "templates.json"
    if source_templates.exists():
        target_anno = clean_root / ".anno"
        target_anno.mkdir(parents=True, exist_ok=True)
        shutil.copy2(source_templates, target_anno / "templates.json")
    # Safety check: no reference frame annotation files may exist in clean root.
    frame_files = list((clean_root / ".anno").glob("frames/*")) if (
        clean_root / ".anno"
    ).exists() else []
    if frame_files:
        raise RuntimeError("clean root unexpectedly contains frame annotations")
    return {
        "clean_root": str(clean_root),
        "copied_images": copied_images,
        "templates_copied": source_templates.exists(),
    }


def compact_payload(action: str, meta: dict) -> dict:
    if not isinstance(meta, dict):
        return {"result": meta}
    keep = {
        "subject",
        "series",
        "frame",
        "kind",
        "frame_stem",
        "frame_index",
        "frame_count",
        "image_size",
        "frame_status",
        "existing_hidden",
        "required_vertebrae",
        "unrecorded",
        "annotations",
        "missing",
        "previous_annotated_frames",
        "next_annotated_frames",
        "templates",
        "template",
        "template_variants",
        "template_coordinate_frame",
        "template_centroid_in_source_image",
        "vertebra",
        "zoom",
        "grid_step",
        "temporal_window",
        "candidate",
        "candidate_centroid",
        "view_bbox",
        "scale",
        "render_size",
        "grid",
        "rows",
        "cols",
        "cells",
        "crop_source",
        "candidates",
        "overlays",
        "notes",
        "landmarks",
        "markers",
        "header_lines",
        "warnings",
        "tiles",
        "results",
        "saved",
        "ok",
        "review_state",
        "source",
        "template_version",
        "template_source",
        "cx",
        "cy",
        "lam",
        "phi_deg",
        "angle_deg",
        "input_mode",
        "lam_clamped",
        "bbox",
        "quad",
        "endplate_points",
        "endplate_angle_deg",
        "deltas",
        "reason",
        "note",
        "messages",
    }
    selected = {}
    for key, value in meta.items():
        if key in keep:
            selected[key] = json_safe(value)
    # Overlays can be large; keep only summary fields if present.
    if "overlays" in selected and isinstance(selected["overlays"], list):
        selected["overlays"] = [
            {
                k: item.get(k)
                for k in (
                    "label",
                    "centroid",
                    "angle_deg",
                    "review_state",
                    "source",
                    "template_version",
                    "detail",
                )
                if isinstance(item, dict) and k in item
            }
            for item in selected["overlays"][:12]
        ]
    if action == "list_templates" and "templates" in selected:
        # Keep template metadata compact yet informative.
        templates = selected["templates"]
        if isinstance(templates, dict):
            compact = {}
            for vert, variants in templates.items():
                if isinstance(variants, list):
                    compact[vert] = [
                        {
                            k: v.get(k)
                            for k in (
                                "version",
                                "source_image",
                                "angle_deg",
                                "area_px2",
                                "linear_size_px",
                                "active",
                            )
                            if isinstance(v, dict) and k in v
                        }
                        for v in variants
                    ]
                else:
                    compact[vert] = variants
            selected["templates"] = compact
    return selected


def _dumps_from(text: str) -> dict | None:
    decoder = json.JSONDecoder()
    for index, char in enumerate(text):
        if char != "{":
            continue
        try:
            obj, _end = decoder.raw_decode(text[index:])
        except Exception:
            continue
        if isinstance(obj, dict) and "action" in obj:
            return obj
    return None


def parse_action(text: str) -> tuple[dict | None, str]:
    if not text:
        return None, "empty response"
    cleaned = text.strip()
    fenced = re.findall(r"```(?:json)?\s*(\{.*?\})\s*```", cleaned, re.S)
    for block in fenced:
        obj = _dumps_from(block)
        if obj is not None:
            return obj, ""
    obj = _dumps_from(cleaned)
    if obj is not None:
        return obj, ""
    return None, "no JSON object with an action field found"


def prune_messages(
    messages: list[dict],
    *,
    keep_images: int = 3,
    keep_tool_texts: int = 6,
) -> list[dict]:
    """Keep the blind action history compact without losing current feedback.

    The model still sees the system guide, its own action JSONs, the newest
    rendered images, and recent tool metadata. Older images and bulky metadata
    are replaced with short markers so long multi-round loops stay affordable.
    The full untruncated history remains in transcript.json/tool_calls.jsonl.
    """
    out: list[dict] = []
    remaining_images = keep_images
    remaining_texts = keep_tool_texts
    # Walk backwards so counts refer to the newest tool-result user messages.
    rewritten: list[dict] = []
    for message in reversed(messages):
        role = message.get("role")
        content = message.get("content")
        if role == "user" and isinstance(content, list):
            is_tool_result = any(
                isinstance(block, dict)
                and block.get("type") == "text"
                and str(block.get("text", "")).startswith("RESULT (")
                for block in content
            )
            if is_tool_result:
                keep_text = remaining_texts > 0
                if keep_text:
                    remaining_texts -= 1
                new_blocks = []
                for block in content:
                    if not isinstance(block, dict):
                        new_blocks.append(block)
                        continue
                    if block.get("type") == "image_url":
                        if remaining_images > 0:
                            remaining_images -= 1
                            new_blocks.append(block)
                        else:
                            new_blocks.append(
                                {
                                    "type": "text",
                                    "text": "[older rendered image omitted; see images/ in run log]",
                                }
                            )
                    elif block.get("type") == "text":
                        if keep_text:
                            new_blocks.append(block)
                        else:
                            new_blocks.append(
                                {
                                    "type": "text",
                                    "text": "[older tool result omitted; use current/rendered metadata]",
                                }
                            )
                    else:
                        new_blocks.append(block)
                rewritten.append({**message, "content": new_blocks})
                continue
        rewritten.append(message)
    out = list(reversed(rewritten))
    return out


def call_model(
    messages: list[dict],
    model: str,
    api_key: str,
    *,
    api_url: str = API_URL,
    max_tokens: int = 1200,
    temperature: float = 0.0,
) -> dict:
    body = {
        "model": model,
        "messages": messages,
        "temperature": temperature,
        "max_tokens": max_tokens,
    }
    data = json.dumps(body, ensure_ascii=False).encode("utf-8")
    last_error = None
    for attempt in range(4):
        req = urllib.request.Request(
            api_url,
            headers={
                "Authorization": "Bearer " + api_key,
                "Content-Type": "application/json",
            },
            data=data,
        )
        started = time.time()
        try:
            with urllib.request.urlopen(req, timeout=180) as response:
                payload = json.loads(response.read().decode("utf-8"))
            elapsed = time.time() - started
            message = payload["choices"][0]["message"]
            return {
                "content": message.get("content") or "",
                "reasoning_content": message.get("reasoning_content"),
                "usage": payload.get("usage") or {},
                "latency_sec": round(elapsed, 3),
                "raw_response": payload,
            }
        except urllib.error.HTTPError as exc:
            detail = exc.read().decode("utf-8", "replace")
            last_error = f"HTTP {exc.code}: {detail}"
            if exc.code in (429, 500, 502, 503, 504) and attempt < 3:
                time.sleep(2.0 * (attempt + 1))
                continue
            raise RuntimeError(last_error) from exc
        except Exception as exc:  # timeout etc.
            last_error = f"{type(exc).__name__}: {exc}"
            if attempt < 3:
                time.sleep(2.0 * (attempt + 1))
                continue
            raise RuntimeError(last_error) from exc
    raise RuntimeError(last_error or "model call failed")


def ensure_template_fixed(obj: Any, action: str) -> Any:
    """Fill fixed template identity and reject explicit different variants."""
    if isinstance(obj, dict):
        candidate_keys = {
            "cx",
            "cy",
            "lam",
            "phi_deg",
            "bbox",
            "quad",
            "endplate_points",
            "endplate_angle_deg",
            "vertebra",
        }
        if candidate_keys & set(obj.keys()) or "candidate" in obj or "seeds" in obj:
            copy = dict(obj)
            version = copy.get("template_version")
            source = copy.get("template_source")
            if version is not None and int(version) != FIXED_TEMPLATE_VERSION:
                raise ValueError(
                    f"fixed template_version={FIXED_TEMPLATE_VERSION} for this run"
                )
            if source is not None and str(source) != FIXED_TEMPLATE_SOURCE:
                raise ValueError(
                    f"fixed template_source={FIXED_TEMPLATE_SOURCE!r} for this run"
                )
            if "vertebra" in copy:
                copy["template_version"] = FIXED_TEMPLATE_VERSION
                copy["template_source"] = FIXED_TEMPLATE_SOURCE
            if "candidate" in copy and isinstance(copy["candidate"], dict):
                copy["candidate"] = ensure_template_fixed(copy["candidate"], action)
            if "seeds" in copy and isinstance(copy["seeds"], list):
                copy["seeds"] = [
                    ensure_template_fixed(seed, action) for seed in copy["seeds"]
                ]
            if "candidates" in copy and isinstance(copy["candidates"], list):
                copy["candidates"] = [
                    ensure_template_fixed(cand, action)
                    for cand in copy["candidates"]
                ]
            return copy
    return obj


def action_execute(
    action: str,
    args: dict,
    *,
    subject: str,
    series: str,
    frame: str,
    run_dir: Path,
    turn: int,
) -> tuple[dict, list[dict], str]:
    """Execute one controlled action against the clean subject root.

    Returns (metadata, images, state_event).  Images are dicts with path/hash.
    """
    from lumbarlabel.core import mcp_ops

    args = dict(args or {})
    images_out: list[dict] = []
    image_dir = run_dir / "images"
    image_dir.mkdir(parents=True, exist_ok=True)

    def out_path(tag: str) -> str:
        safe = re.sub(r"[^A-Za-z0-9_]+", "_", str(args.get("vertebra", "")))[:20]
        name = f"turn_{turn:02d}_{tag}{('_' + safe) if safe else ''}.png"
        return str(image_dir / name)

    def record_image(meta: dict) -> None:
        path_str = meta.get("path") if isinstance(meta, dict) else None
        if not path_str:
            return
        path = Path(path_str)
        if not path.exists():
            return
        digest = sha256_file(path)
        with Image.open(path) as im:
            size = [int(im.width), int(im.height)]
        images_out.append(
            {"path": str(path), "sha256": digest, "size": size}
        )

    if action == "get_frame_context":
        meta = mcp_ops.get_frame_context(
            subject, series, frame, include_annotations=False
        )
        return compact_payload(action, meta), images_out, "context"
    if action == "list_templates":
        meta = mcp_ops.list_templates(subject, args.get("vertebra"))
        return compact_payload(action, meta), images_out, "templates"
    if action == "get_annotation_guide":
        return {"note": "Full guide is already included in the system prompt."}, images_out, "guide"

    if action == "render_template_atlas":
        meta = mcp_ops.render_template_atlas(
            subject,
            template_version=FIXED_TEMPLATE_VERSION,
            template_source=FIXED_TEMPLATE_SOURCE,
            max_size=int(args.get("max_size", 1100)),
            grid=bool(args.get("grid", False)),
            denoise=bool(args.get("denoise", True)),
            output_path=out_path("atlas"),
            data_root=str(Path(os.environ["LUMBARLABEL_DATA_ROOT"])),
        )
        record_image(meta)
        return compact_payload(action, meta), images_out, "atlas"

    if action == "render_template":
        meta = mcp_ops.render_template(
            subject,
            str(args["vertebra"]),
            version=FIXED_TEMPLATE_VERSION,
            source=FIXED_TEMPLATE_SOURCE,
            output_path=out_path("template"),
            data_root=str(Path(os.environ["LUMBARLABEL_DATA_ROOT"])),
        )
        record_image(meta)
        return compact_payload(action, meta), images_out, "template"

    if action == "render_frame":
        candidates = args.get("candidates")
        if isinstance(candidates, dict):
            candidates = [candidates]
        if isinstance(candidates, list):
            candidates = [
                ensure_template_fixed(c, action) for c in candidates
            ]
        meta = mcp_ops.render_frame(
            subject,
            series,
            frame,
            candidates=candidates,
            show_existing=False,
            grid=bool(args.get("grid", True)),
            enhance=bool(args.get("enhance", True)),
            denoise=bool(args.get("denoise", True)),
            temporal_window=args.get("temporal_window"),
            invert=args.get("invert"),
            crop_bbox=args.get("crop_bbox"),
            zoom=args.get("zoom"),
            max_size=int(args.get("max_size", 1200)),
            grid_step=args.get("grid_step"),
            title="",
            auto_crop=bool(args.get("auto_crop", False)),
            output_path=out_path("frame"),
            data_root=str(Path(os.environ["LUMBARLABEL_DATA_ROOT"])),
        )
        record_image(meta)
        return compact_payload(action, meta), images_out, "render_frame"

    if action == "render_grid":
        meta = mcp_ops.render_grid(
            subject,
            series,
            frame,
            bbox=args.get("bbox"),
            rows=int(args.get("rows", 4)),
            cols=int(args.get("cols", 4)),
            max_size=int(args.get("max_size", 900)),
            denoise=bool(args.get("denoise", True)),
            temporal_window=args.get("temporal_window"),
            title="",
            output_path=out_path("grid"),
        )
        record_image(meta)
        return compact_payload(action, meta), images_out, "render_grid"

    if action == "render_landmarks":
        meta = mcp_ops.render_landmarks(
            subject,
            series,
            frame,
            args.get("landmarks", []),
            bbox=args.get("bbox"),
            zoom=args.get("zoom"),
            grid=bool(args.get("grid", True)),
            temporal_window=args.get("temporal_window"),
            denoise=bool(args.get("denoise", True)),
            max_size=int(args.get("max_size", 1000)),
            output_path=out_path("landmarks"),
        )
        record_image(meta)
        return compact_payload(action, meta), images_out, "render_landmarks"

    if action == "render_vertebra":
        cand = args.get("candidate")
        if cand is not None:
            cand = ensure_template_fixed(cand, action)
        meta = mcp_ops.render_vertebra(
            subject,
            series,
            frame,
            str(args["vertebra"]),
            candidate=cand,
            template_version=FIXED_TEMPLATE_VERSION,
            template_source=FIXED_TEMPLATE_SOURCE,
            zoom=float(args.get("zoom", 3.0)),
            grid_step=float(args.get("grid_step", 25.0)),
            show_existing=False,
            focus_endplate=bool(args.get("focus_endplate", False)),
            denoise=bool(args.get("denoise", True)),
            temporal_window=args.get("temporal_window"),
            output_path=out_path("vertebra"),
        )
        record_image(meta)
        return compact_payload(action, meta), images_out, "render_vertebra"

    if action == "render_candidate_sweep":
        cand = ensure_template_fixed(args.get("candidate"), action)
        meta = mcp_ops.render_candidate_sweep(
            subject,
            series,
            frame,
            str(args["vertebra"]),
            cand,
            angle_offsets=args.get("angle_offsets"),
            scale_factors=args.get("scale_factors"),
            temporal_window=args.get("temporal_window"),
            denoise=bool(args.get("denoise", True)),
            grid=bool(args.get("grid", False)),
            tile_size=int(args.get("tile_size", 300)),
            output_path=out_path("sweep"),
        )
        record_image(meta)
        return compact_payload(action, meta), images_out, "sweep"

    if action == "adjust_candidate":
        meta = mcp_ops.adjust_candidate(
            args["candidate"],
            dx=float(args.get("dx", 0.0)),
            dy=float(args.get("dy", 0.0)),
            scale_factor=float(args.get("scale_factor", 1.0)),
            rotate_deg=float(args.get("rotate_deg", 0.0)),
        )
        return compact_payload(action, meta), images_out, "adjust"

    if action == "propose_chain_from_seed":
        cand = args.get("candidate")
        if cand is not None:
            cand = ensure_template_fixed(cand, action)
        meta = mcp_ops.propose_chain_from_seed(
            subject,
            series,
            frame,
            str(args["vertebra"]),
            candidate=cand,
            template_version=FIXED_TEMPLATE_VERSION,
            template_source=FIXED_TEMPLATE_SOURCE,
        )
        return compact_payload(action, meta), images_out, "chain_seed"

    if action == "propose_chain_from_seeds":
        seeds = [
            ensure_template_fixed(seed, action)
            for seed in args.get("seeds", [])
        ]
        meta = mcp_ops.propose_chain_from_seeds(
            subject, series, frame, seeds
        )
        return compact_payload(action, meta), images_out, "chain_seeds"

    if action == "save_draft":
        candidate = dict(args)
        candidate = ensure_template_fixed(candidate, action)
        vertebra = str(candidate.pop("vertebra"))
        meta = mcp_ops.save_draft(
            subject,
            series,
            frame,
            vertebra,
            candidate.get("cx"),
            candidate.get("cy"),
            candidate.get("lam"),
            candidate.get("phi_deg"),
            sign=candidate.get("sign"),
            template_version=FIXED_TEMPLATE_VERSION,
            template_source=FIXED_TEMPLATE_SOURCE,
            bbox=candidate.get("bbox"),
            quad=candidate.get("quad"),
            endplate_points=candidate.get("endplate_points"),
            endplate_angle_deg=candidate.get("endplate_angle_deg"),
            source="llm",
            overwrite_confirmed=False,
            data_root=str(Path(os.environ["LUMBARLABEL_DATA_ROOT"])),
        )
        return compact_payload(action, meta), images_out, "save"

    if action == "save_drafts":
        candidates = [
            ensure_template_fixed(c, action) for c in args.get("candidates", [])
        ]
        meta = mcp_ops.save_drafts(
            subject,
            series,
            frame,
            candidates,
            source="llm",
            overwrite_confirmed=False,
            data_root=str(Path(os.environ["LUMBARLABEL_DATA_ROOT"])),
        )
        return compact_payload(action, meta), images_out, "save"

    if action == "mark_missing":
        meta = mcp_ops.mark_missing(
            subject,
            series,
            frame,
            str(args["vertebra"]),
            reason=str(args.get("reason", "other")),
            note=str(args.get("note", "")),
            overwrite_confirmed=False,
            source="llm",
            data_root=str(Path(os.environ["LUMBARLABEL_DATA_ROOT"])),
        )
        return compact_payload(action, meta), images_out, "missing"

    if action == "finish_annotation":
        return {"ok": True, "finished": True}, images_out, "finish"

    raise ValueError(f"unknown action: {action}")


def _write_json(path: Path, obj: Any) -> None:
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text(
        json.dumps(json_safe(obj), ensure_ascii=False, indent=2), encoding="utf-8"
    )


def update_parameter_history(
    history: dict[str, list[dict]], turn: int, action: str, args: dict, meta: dict
) -> None:
    def add(vertebra: str, candidate: Any, source: str) -> None:
        if not isinstance(candidate, dict):
            return
        history.setdefault(vertebra, []).append(
            {
                "turn": turn,
                "action": action,
                "source": source,
                "candidate": {
                    k: candidate.get(k)
                    for k in (
                        "cx",
                        "cy",
                        "lam",
                        "phi_deg",
                        "angle_deg",
                        "bbox",
                        "quad",
                        "endplate_points",
                        "input_mode",
                        "sign",
                        "template_version",
                        "template_source",
                        "deltas",
                    )
                    if candidate.get(k) is not None
                },
            }
        )

    if action == "adjust_candidate":
        add(
            str(meta.get("vertebra", "candidate")) if isinstance(meta, dict) else "candidate",
            meta,
            "adjusted",
        )
    for key in ("candidate",):
        cand = meta.get(key) if isinstance(meta, dict) else None
        if isinstance(cand, dict) and cand.get("vertebra"):
            add(str(cand["vertebra"]), cand, "resolved")
    for key in ("candidates", "results", "tiles", "proposals"):
        values = meta.get(key) if isinstance(meta, dict) else None
        if isinstance(values, list):
            for item in values:
                if isinstance(item, dict) and item.get("vertebra"):
                    add(str(item["vertebra"]), item, key)
    if isinstance(meta, dict) and meta.get("vertebra") and (
        "cx" in meta or "lam" in meta
    ):
        add(str(meta["vertebra"]), meta, action)


def lock_predictions(
    run_dir: Path,
    *,
    subject: str,
    series: str,
    frame: str,
    unsure: dict,
    notes: str,
    finished: bool,
) -> dict:
    from lumbarlabel.core import mcp_ops
    from lumbarlabel.core.session import Session
    from lumbarlabel.core.store import scan_subject

    root = Path(os.environ["LUMBARLABEL_DATA_ROOT"]) / subject
    entries = scan_subject(root)
    entry = next(e for e in entries if e.name == series)
    image_path = next(p for p in entry.images if p.name == frame or p.stem == frame)
    with Image.open(image_path) as im:
        width, height = im.size
    session = Session(root)
    annotation = session.open_image(image_path, width, height)
    measurements = {}
    for vertebra, m in sorted(annotation.vertebrae.items()):
        measurements[vertebra] = json_safe(m.to_dict())
    missing = {
        vertebra: json_safe(record.to_dict())
        for vertebra, record in sorted(annotation.missing.items())
    }
    data_root = str(Path(os.environ["LUMBARLABEL_DATA_ROOT"]))
    # Final locked overlay rendered only from saved drafts, blind.
    candidate_list = []
    for vertebra, m in sorted(annotation.vertebrae.items()):
        if m.transform is None:
            continue
        candidate_list.append(
            {
                "vertebra": vertebra,
                "cx": m.transform.cx,
                "cy": m.transform.cy,
                "lam": m.transform.lam,
                "phi_deg": m.transform.phi_deg,
                "sign": m.sign,
                "template_version": m.template_version,
                "template_source": m.template_source,
            }
        )
    final_path = run_dir / "final_locked.png"
    meta = mcp_ops.render_frame(
        subject,
        series,
        frame,
        candidates=candidate_list,
        show_existing=False,
        grid=True,
        denoise=True,
        output_path=str(final_path),
        title="",
        data_root=data_root,
    )
    locked = {
        "subject": subject,
        "series": series,
        "frame": frame,
        "image_size": [int(width), int(height)],
        "template_version": FIXED_TEMPLATE_VERSION,
        "template_source": FIXED_TEMPLATE_SOURCE,
        "measurements": measurements,
        "missing": missing,
        "unsure": unsure or {},
        "notes": notes or "",
        "finished": bool(finished),
        "final_overlay_image": str(final_path),
        "final_overlay_sha256": sha256_file(final_path),
        "saved_count": len(measurements),
    }
    locked_path = run_dir / "locked_predictions.json"
    _write_json(locked_path, locked)
    manifest = {
        "locked_at": datetime.now().isoformat(timespec="seconds"),
        "locked_predictions_sha256": sha256_file(locked_path),
        "final_overlay_sha256": locked["final_overlay_sha256"],
        "final_render_meta": compact_payload("final", meta),
        "ground_truth_read": False,
    }
    _write_json(run_dir / "lock_manifest.json", manifest)
    return locked


def run_eval(args: argparse.Namespace) -> None:
    from lumbarlabel.core import mcp_ops

    real_subject = args.real_subject
    clean_root = Path(args.clean_root)
    if args.prepare or not clean_root.exists():
        prep = prepare_clean_root(real_subject, clean_root)
        print("prepared clean root:", json.dumps(prep, ensure_ascii=False))
    root_parent = clean_root.parent
    os.environ["LUMBARLABEL_DATA_ROOT"] = str(root_parent)
    os.environ.pop("LUMBARLABEL_ALLOW_ANY_PATH", None)
    subject = clean_root.name
    series_list = mcp_ops.list_series(subject)
    low = [item for item in series_list if item.get("kind") == "low_dose"]
    if not low:
        raise RuntimeError("no low_dose series in clean root")
    series = low[0]["name"]
    frame = args.frame
    if not Path(frame).suffix:
        frame = frame + ".jpg"
    matches = [
        item["name"]
        for item in mcp_ops.list_frames(subject, series, limit=1000)["frames"]
        if item["name"] == frame or Path(item["name"]).stem == Path(frame).stem
    ]
    if not matches:
        raise RuntimeError(f"frame not found: {frame}")
    frame = matches[0]

    run_dir = Path(args.out_dir)
    run_dir.mkdir(parents=True, exist_ok=True)
    guides = load_guides(args.condition, args.baseline_commit)
    api_key = os.environ.get(args.api_key_env)
    if not api_key:
        raise RuntimeError(f"missing API key env var: {args.api_key_env}")

    protocol = ACTION_PROTOCOL
    system_prompt = (
        guides["instructions"]
        + "\n\n"
        + guides["guide"]
        + "\n\n"
        + protocol
        + f"\nBlind run context: subject={subject}, series={series}, frame={frame}."
    )
    user_intro = (
        f"Annotate frame {frame} of series {series} (subject {subject}) using the "
        "fixed template v1 / 高剂量X线/R01.jpg. All existing annotations are hidden. "
        "Follow the multi-round visual workflow: establish S1→L1 hierarchy and curved "
        "chain first, give initial values, inspect rendered feedback, adjust in small "
        "evidence-based steps and re-render, then save drafts or abstain/finish. "
        "Return your first JSON action now."
    )
    messages: list[dict] = [
        {"role": "system", "content": system_prompt},
        {"role": "user", "content": user_intro},
    ]
    transcript: list[dict] = [
        {"role": "system", "content": system_prompt},
        {"role": "user", "content": user_intro},
    ]
    config = {
        "condition": args.condition,
        "model": args.model,
        "api_url": args.api_url,
        "frame": frame,
        "series": series,
        "subject": subject,
        "template_version": FIXED_TEMPLATE_VERSION,
        "template_source": FIXED_TEMPLATE_SOURCE,
        "max_turns": args.max_turns,
        "temperature": args.temperature,
        "baseline_commit": args.baseline_commit,
        "clean_root": str(clean_root),
        "real_subject_used_for_run": str(real_subject),
        "guides": {k: v for k, v in guides.items() if k not in ("instructions", "guide")},
        "system_prompt_sha256": sha256_bytes(system_prompt.encode("utf-8")),
        "ground_truth_read": False,
        "started_at": datetime.now().isoformat(timespec="seconds"),
    }
    _write_json(run_dir / "run_config.json", config)
    _write_json(run_dir / "system_prompt.txt", {"content": system_prompt})

    tool_log: list[dict] = []
    param_history: dict[str, list[dict]] = {}
    usage_total = {"prompt_tokens": 0, "completion_tokens": 0, "total_tokens": 0}
    total_latency = 0.0
    action_counts: dict[str, int] = {}
    unsure: dict = {}
    finish_notes = ""
    finished = False
    started_wall = time.time()
    saved_turn_count = 0
    save_attempted_levels: set[str] = set()

    for turn in range(1, args.max_turns + 1):
        reminder = ""
        if turn == args.max_turns:
            reminder = (
                "\n\nFINAL TURN: review the latest image, save any acceptable draft "
                "now (or mark_missing), then call finish_annotation with unsure notes."
            )
        call_messages = prune_messages(messages)
        if reminder:
            call_messages.append({"role": "user", "content": reminder})
        response = call_model(
            call_messages,
            args.model,
            api_key,
            api_url=args.api_url,
            max_tokens=args.max_tokens,
            temperature=args.temperature,
        )
        usage = response["usage"]
        for key in usage_total:
            usage_total[key] += int(usage.get(key, 0) or 0)
        total_latency += float(response["latency_sec"])
        content = response["content"]
        transcript.append(
            {
                "turn": turn,
                "role": "assistant",
                "content": content,
                "reasoning_content": response.get("reasoning_content"),
                "usage": usage,
                "latency_sec": response["latency_sec"],
            }
        )
        action, parse_error = parse_action(content)
        if action is None:
            tool_log.append(
                {
                    "turn": turn,
                    "action": None,
                    "parse_error": parse_error,
                    "content_preview": content[:500],
                    "usage": usage,
                    "latency_sec": response["latency_sec"],
                }
            )
            messages.append({"role": "assistant", "content": content})
            messages.append(
                {
                    "role": "user",
                    "content": "INVALID RESPONSE: "
                    + parse_error
                    + '. Return ONLY one JSON object like {"action":"render_frame","args":{...},"why":"..."}.',
                }
            )
            continue
        action_name = str(action.get("action", ""))
        action_args = action.get("args") if isinstance(action.get("args"), dict) else {}
        why = str(action.get("why", ""))
        action_counts[action_name] = action_counts.get(action_name, 0) + 1
        try:
            meta, images_out, event = action_execute(
                action_name,
                action_args,
                subject=subject,
                series=series,
                frame=frame,
                run_dir=run_dir,
                turn=turn,
            )
            error = None
        except Exception as exc:  # return error to model, keep loop alive
            meta = {"error": f"{type(exc).__name__}: {exc}"}
            images_out = []
            event = "error"
            error = f"{type(exc).__name__}: {exc}"
        if action_name in ("finish_annotation",):
            finished = True
            unsure = action_args.get("unsure") if isinstance(action_args.get("unsure"), dict) else {}
            finish_notes = str(action_args.get("notes", ""))
        if action_name in ("save_draft",):
            save_attempted_levels.add(str(action_args.get("vertebra", "")))
        if action_name in ("save_drafts",):
            for cand in action_args.get("candidates", []):
                if isinstance(cand, dict):
                    save_attempted_levels.add(str(cand.get("vertebra", "")))
        if action_name in ("save_draft", "save_drafts") and not error:
            saved_turn_count += 1
        update_parameter_history(param_history, turn, action_name, action_args, meta)
        tool_record = {
            "turn": turn,
            "action": action_name,
            "args": json_safe(action_args),
            "why": why,
            "event": event,
            "error": error,
            "result": meta,
            "images": images_out,
            "usage": usage,
            "latency_sec": response["latency_sec"],
        }
        tool_log.append(tool_record)
        # Store assistant action and return a user message with metadata + images.
        assistant_text = json.dumps(
            {"action": action_name, "args": action_args, "why": why},
            ensure_ascii=False,
        )
        messages.append({"role": "assistant", "content": assistant_text})
        transcript.append(
            {
                "turn": turn,
                "role": "assistant_action",
                "action": assistant_text,
                "event": event,
                "error": error,
                "images": images_out,
                "result": meta,
            }
        )
        if finished:
            messages.append(
                {
                    "role": "user",
                    "content": "Annotation finished; predictions locked from saved drafts.",
                }
            )
            break
        result_text = json.dumps(meta, ensure_ascii=False)
        if len(result_text) > 4000:
            result_text = result_text[:4000] + " ... [metadata truncated]"
        content_blocks: list[dict] = [
            {
                "type": "text",
                "text": f"RESULT ({action_name}, turn {turn}):\n{result_text}\n"
                + (
                    "ERROR: fix the arguments.\n"
                    if error
                    else "Inspect the returned image; choose next JSON action."
                ),
            }
        ]
        for image_info in images_out:
            data = Path(image_info["path"]).read_bytes()
            b64 = base64.b64encode(data).decode("ascii")
            content_blocks.append(
                {
                    "type": "image_url",
                    "image_url": {"url": "data:image/png;base64," + b64},
                }
            )
        messages.append({"role": "user", "content": content_blocks})
        transcript.append(
            {
                "turn": turn,
                "role": "tool_result_user",
                "text": result_text,
                "images": images_out,
                "error": error,
            }
        )

    locked = lock_predictions(
        run_dir,
        subject=subject,
        series=series,
        frame=frame,
        unsure=unsure,
        notes=finish_notes,
        finished=finished,
    )
    config.update(
        {
            "finished": finished,
            "turns_used": len(tool_log),
            "usage_total": usage_total,
            "total_api_latency_sec": round(total_latency, 3),
            "wall_time_sec": round(time.time() - started_wall, 3),
            "action_counts": action_counts,
            "save_turns": saved_turn_count,
            "completed_at": datetime.now().isoformat(timespec="seconds"),
        }
    )
    _write_json(run_dir / "run_config.json", config)
    with (run_dir / "tool_calls.jsonl").open("w", encoding="utf-8") as handle:
        for row in tool_log:
            handle.write(json.dumps(json_safe(row), ensure_ascii=False) + "\n")
    _write_json(run_dir / "parameter_history.json", param_history)
    _write_json(run_dir / "transcript.json", transcript)
    print(
        json.dumps(
            {
                "run_dir": str(run_dir),
                "condition": args.condition,
                "frame": frame,
                "turns": len(tool_log),
                "finished": finished,
                "saved": locked["saved_count"],
                "missing": list(locked["missing"].keys()),
                "usage_total": usage_total,
                "action_counts": action_counts,
                "locked_sha256": sha256_file(run_dir / "locked_predictions.json"),
            },
            ensure_ascii=False,
            indent=2,
        )
    )


# ---------------------------------------------------------------------------
# evaluation (only after locking)
# ---------------------------------------------------------------------------
def polygon_area(points: np.ndarray) -> float:
    if len(points) < 3:
        return 0.0
    x = points[:, 0]
    y = points[:, 1]
    return float(0.5 * abs(np.dot(x, np.roll(y, -1)) - np.dot(y, np.roll(x, -1))))


def polygon_iou(contour_a, contour_b, supersample: int = 2) -> float:
    a = np.asarray(contour_a, dtype=float)
    b = np.asarray(contour_b, dtype=float)
    if len(a) < 3 or len(b) < 3:
        return 0.0
    low = np.floor(np.minimum(a.min(axis=0), b.min(axis=0))).astype(int) - 2
    high = np.ceil(np.maximum(a.max(axis=0), b.max(axis=0))).astype(int) + 2
    width = int(max(high[0] - low[0], 1))
    height = int(max(high[1] - low[1], 1))
    mask_a = Image.new("1", (width * supersample, height * supersample), 0)
    mask_b = Image.new("1", (width * supersample, height * supersample), 0)
    da = ImageDraw.Draw(mask_a)
    db = ImageDraw.Draw(mask_b)
    da.polygon(
        [((x - low[0]) * supersample, (y - low[1]) * supersample) for x, y in a],
        fill=1,
    )
    db.polygon(
        [((x - low[0]) * supersample, (y - low[1]) * supersample) for x, y in b],
        fill=1,
    )
    arr_a = np.asarray(mask_a, dtype=bool)
    arr_b = np.asarray(mask_b, dtype=bool)
    union = np.logical_or(arr_a, arr_b).sum()
    if union == 0:
        return 0.0
    return float(np.logical_and(arr_a, arr_b).sum() / union)


def angle_diff_abs(a: float, b: float) -> float:
    diff = (float(a) - float(b) + 90.0) % 180.0 - 90.0
    return abs(diff)


def evaluate_run(run_dir: Path, reference_root: Path) -> dict:
    from lumbarlabel.core.models import Template
    from lumbarlabel.core.session import Session
    from lumbarlabel.core.store import scan_subject

    locked_path = run_dir / "locked_predictions.json"
    manifest_path = run_dir / "lock_manifest.json"
    locked = json.loads(locked_path.read_text(encoding="utf-8"))
    manifest = json.loads(manifest_path.read_text(encoding="utf-8"))
    if manifest.get("locked_predictions_sha256") != sha256_file(locked_path):
        raise RuntimeError(f"locked predictions hash mismatch: {run_dir}")
    config = json.loads((run_dir / "run_config.json").read_text(encoding="utf-8"))
    subject = locked["subject"]
    series = locked["series"]
    frame = locked["frame"]
    real_subject = reference_root / subject
    entry = next(e for e in scan_subject(real_subject) if e.name == series)
    image_path = next(
        p for p in entry.images if p.name == frame or p.stem == Path(frame).stem
    )
    with Image.open(image_path) as im:
        width, height = im.size
    session = Session(real_subject)
    reference_path = session.store.frame_path(image_path)
    if not reference_path.exists():
        result = {
            "run_dir": str(run_dir),
            "condition": config.get("condition"),
            "model": config.get("model"),
            "frame": frame,
            "series": series,
            "subject": subject,
            "no_reference": True,
            "locked_predictions_sha256": manifest.get("locked_predictions_sha256"),
            "final_overlay_sha256": locked.get("final_overlay_sha256"),
            "saved_levels": sorted(locked.get("measurements", {}).keys()),
            "missing_levels": sorted(locked.get("missing", {}).keys()),
            "notes": locked.get("notes"),
            "unsure": locked.get("unsure"),
            "cost": {
                "turns": config.get("turns_used"),
                "action_counts": config.get("action_counts"),
                "usage_total": config.get("usage_total"),
                "total_api_latency_sec": config.get("total_api_latency_sec"),
                "wall_time_sec": config.get("wall_time_sec"),
                "images_seen": len(list((run_dir / "images").glob("*.png"))),
            },
        }
        _write_json(run_dir / "evaluation.json", result)
        return result
    reference = session.open_image(image_path, width, height)
    reference_measurements = dict(reference.vertebrae)
    reference_missing = dict(reference.missing)

    predictions = locked["measurements"]
    missing_pred = locked["missing"]
    ref_levels = sorted(reference_measurements)
    pred_levels = sorted(predictions)
    rows = {}
    for level in sorted(set(ref_levels) | set(pred_levels)):
        ref = reference_measurements.get(level)
        pred = predictions.get(level)
        row: dict[str, Any] = {
            "reference_present": ref is not None,
            "predicted": pred is not None,
            "predicted_missing_record": level in missing_pred,
            "abstained": ref is not None and pred is None,
        }
        if ref is not None:
            ref_c = np.asarray(ref.centroid, dtype=float)
            row["reference_cx"] = round(float(ref.transform.cx if ref.transform else ref_c[0]), 3)
            row["reference_cy"] = round(float(ref.transform.cy if ref.transform else ref_c[1]), 3)
            row["reference_lam"] = round(float(ref.transform.lam if ref.transform else 1.0), 5)
            row["reference_angle_deg"] = round(float(ref.angle_deg), 3)
            row["reference_template_version"] = int(ref.template_version)
            row["reference_template_source"] = ref.template_source
            row["reference_missing"] = False
        if pred is not None:
            pred_c = np.asarray(pred["centroid"], dtype=float)
            transform = pred.get("transform") or {}
            row["predicted_cx"] = round(float(transform.get("cx", pred_c[0])), 3)
            row["predicted_cy"] = round(float(transform.get("cy", pred_c[1])), 3)
            row["predicted_lam"] = round(float(transform.get("lam", 1.0)), 5)
            row["predicted_angle_deg"] = round(float(pred["angle_deg"]), 3)
            row["edge_score"] = pred.get("edge_score")
        if ref is not None and pred is not None:
            ref_c = np.asarray(ref.centroid, dtype=float)
            pred_c = np.asarray(pred["centroid"], dtype=float)
            delta = ref_c - pred_c
            centroid_err = float(np.linalg.norm(delta))
            angle_err = angle_diff_abs(pred["angle_deg"], ref.angle_deg)
            pred_lam = float(
                (pred.get("transform") or {}).get("lam", 1.0)
            )
            ref_lam = float(
                (ref.transform.lam if ref.transform else 1.0)
            )
            lam_rel = (pred_lam - ref_lam) / ref_lam * 100.0 if ref_lam else 0.0
            iou = polygon_iou(pred["contour"], ref.contour, supersample=2)
            row.update(
                {
                    "centroid_error_px": round(centroid_err, 3),
                    "dx_to_ref_px": round(float(delta[0]), 3),
                    "dy_to_ref_px": round(float(delta[1]), 3),
                    "angle_error_deg": round(angle_err, 3),
                    "lambda_rel_error_pct": round(lam_rel, 3),
                    "lambda_abs_rel_error_pct": round(abs(lam_rel), 3),
                    "iou": round(iou, 4),
                    "level_correct": False,
                }
            )
        elif ref is not None and pred is None:
            row["abstain_reason"] = (
                missing_pred[level].get("reason")
                if level in missing_pred
                else "not_saved"
            )
        if pred is not None:
            # Level assignment: nearest reference centroid among reference-present levels.
            if reference_measurements:
                pred_c = np.asarray(pred["centroid"], dtype=float)
                nearest = min(
                    reference_measurements.items(),
                    key=lambda item: float(
                        np.linalg.norm(
                            np.asarray(item[1].centroid, dtype=float) - pred_c
                        )
                    ),
                )
                row["nearest_reference_level"] = nearest[0]
                row["nearest_reference_distance_px"] = round(
                    float(
                        np.linalg.norm(
                            np.asarray(nearest[1].centroid, dtype=float) - pred_c
                        )
                    ),
                    3,
                )
                row["level_correct"] = nearest[0] == level
            else:
                row["nearest_reference_level"] = None
                row["level_correct"] = False
        rows[level] = row

    # Reference geometry sanity: current template + reference transform should
    # reproduce the reference contour (checks representation/tool geometry, not vision).
    template_cache: dict[tuple, Template] = {}
    ref_geometry = {}
    for level, ref in reference_measurements.items():
        if ref.transform is None:
            ref_geometry[level] = {"reproducible": False, "reason": "no transform"}
            continue
        key = (ref.vertebra, int(ref.template_version), ref.template_source)
        try:
            if key not in template_cache:
                template = None
                for variant in session.template_variants_for(ref.vertebra):
                    if int(variant.version) == int(ref.template_version) and (
                        not ref.template_source
                        or variant.source_image == ref.template_source
                    ):
                        template = variant
                        break
                if template is None:
                    active = session.template(ref.vertebra)
                    if active is not None and int(active.version) == int(ref.template_version):
                        template = active
                if template is None:
                    raise ValueError(
                        f"template v{ref.template_version} {ref.template_source!r} not found"
                    )
                template_cache[key] = template
            template = template_cache[key]
            from lumbarlabel.core import geometry

            reproduced = geometry.similarity_apply(
                template.contour_array(),
                template.centroid_array(),
                (ref.transform.cx, ref.transform.cy),
                ref.transform.lam,
                ref.transform.phi_deg,
            )
            ref_geometry[level] = {
                "reproducible": True,
                "iou_against_reference_contour": round(
                    polygon_iou(reproduced, ref.contour, supersample=2), 4
                ),
                "template_version": int(ref.template_version),
                "template_source": ref.template_source,
            }
        except Exception as exc:
            ref_geometry[level] = {
                "reproducible": False,
                "reason": f"{type(exc).__name__}: {exc}",
            }

    # Summary metrics on reference-present levels.
    scored = [
        row
        for row in rows.values()
        if row.get("reference_present")
    ]
    predicted_scored = [row for row in scored if row.get("predicted")]
    def mean(key: str, subset=predicted_scored) -> float | None:
        vals = [row[key] for row in subset if key in row and row[key] is not None]
        return round(float(np.mean(vals)), 4) if vals else None

    def per_level_summary(level: str) -> dict:
        return rows.get(level, {})

    n_ref = len(scored)
    n_pred = len(predicted_scored)
    summary = {
        "reference_present_count": n_ref,
        "predicted_on_ref_count": n_pred,
        "abstention_count": n_ref - n_pred,
        "abstention_rate": round((n_ref - n_pred) / n_ref, 4) if n_ref else None,
        "level_correct_count": sum(1 for row in predicted_scored if row.get("level_correct")),
        "level_correct_rate_among_predicted": (
            round(
                sum(1 for row in predicted_scored if row.get("level_correct"))
                / n_pred,
                4,
            )
            if n_pred
            else None
        ),
        "mean_centroid_error_px": mean("centroid_error_px"),
        "mean_abs_dx_px": round(
            float(np.mean([abs(r["dx_to_ref_px"]) for r in predicted_scored])), 3
        ) if predicted_scored else None,
        "mean_abs_dy_px": round(
            float(np.mean([abs(r["dy_to_ref_px"]) for r in predicted_scored])), 3
        ) if predicted_scored else None,
        "mean_angle_error_deg": mean("angle_error_deg"),
        "mean_lambda_abs_rel_error_pct": mean("lambda_abs_rel_error_pct"),
        "mean_iou": mean("iou"),
        "min_iou": round(min(r["iou"] for r in predicted_scored), 4) if predicted_scored else None,
        "edge_score_pred_mean": round(
            float(np.mean([r["edge_score"] for r in predicted_scored if r.get("edge_score") is not None])),
            5,
        ) if any(r.get("edge_score") is not None for r in predicted_scored) else None,
        "edge_score_ref_mean": round(
            float(np.mean([m.edge_score for m in reference_measurements.values() if m.edge_score is not None])),
            5,
        ) if any(m.edge_score is not None for m in reference_measurements.values()) else None,
        "reference_missing_records": {
            level: record.to_dict() for level, record in reference_missing.items()
        },
        "predictions_on_reference_missing": {
            level: {
                "predicted": level in predictions,
                "missing_record": level in missing_pred,
            }
            for level in reference_missing
        },
        "level_correct_present": {
            level: bool(rows.get(level, {}).get("level_correct"))
            for level in ref_levels
        },
    }
    cost = {
        "turns": config.get("turns_used"),
        "action_counts": config.get("action_counts"),
        "usage_total": config.get("usage_total"),
        "api_calls": sum(
            1 for line in (run_dir / "tool_calls.jsonl").read_text(encoding="utf-8").splitlines()
            if line.strip()
        ) + (1 if not locked.get("finished") else 0),
        "total_api_latency_sec": config.get("total_api_latency_sec"),
        "wall_time_sec": config.get("wall_time_sec"),
        "images_seen": len(list((run_dir / "images").glob("*.png"))),
    }
    result = {
        "run_dir": str(run_dir),
        "condition": config.get("condition"),
        "model": config.get("model"),
        "frame": frame,
        "series": series,
        "subject": subject,
        "locked_predictions_sha256": manifest.get("locked_predictions_sha256"),
        "final_overlay_sha256": locked.get("final_overlay_sha256"),
        "rows": rows,
        "level_metrics": {
            "all_reference_levels": summary,
            "L1_only": rows.get("L1"),
            "L5_only": rows.get("L5"),
            "L2_L5": {
                "predicted_count": sum(
                    1 for level in ("L2", "L3", "L4", "L5") if rows.get(level, {}).get("predicted")
                    and rows.get(level, {}).get("reference_present")
                ),
                "mean_iou": round(
                    float(
                        np.mean(
                            [
                                rows[level]["iou"]
                                for level in ("L2", "L3", "L4", "L5")
                                if rows.get(level, {}).get("predicted")
                                and rows.get(level, {}).get("reference_present")
                            ]
                        )
                    ),
                    4,
                ) if any(
                    rows.get(level, {}).get("predicted")
                    and rows.get(level, {}).get("reference_present")
                    for level in ("L2", "L3", "L4", "L5")
                ) else None,
                "mean_centroid_error_px": round(
                    float(
                        np.mean(
                            [
                                rows[level]["centroid_error_px"]
                                for level in ("L2", "L3", "L4", "L5")
                                if rows.get(level, {}).get("predicted")
                                and rows.get(level, {}).get("reference_present")
                            ]
                        )
                    ),
                    3,
                ) if any(
                    rows.get(level, {}).get("predicted")
                    and rows.get(level, {}).get("reference_present")
                    for level in ("L2", "L3", "L4", "L5")
                ) else None,
            },
        },
        "reference_geometry_sanity": ref_geometry,
        "cost": cost,
        "notes": locked.get("notes"),
        "unsure": locked.get("unsure"),
    }
    _write_json(run_dir / "evaluation.json", result)
    return result


def evaluate_all(args: argparse.Namespace) -> None:
    runs_root = Path(args.runs_root)
    run_dirs = sorted(
        path.parent for path in runs_root.glob("*/locked_predictions.json")
    )
    if not run_dirs:
        raise RuntimeError(f"no locked runs found below {runs_root}")
    results = [
        evaluate_run(run_dir, Path(args.reference_root)) for run_dir in run_dirs
    ]
    _write_json(runs_root / "evaluation_summary.json", results)
    print(f"evaluated {len(results)} runs -> {runs_root / 'evaluation_summary.json'}")
    for result in results:
        if result.get("no_reference"):
            print(
                f"{result['condition']:8s} {result['frame']:10s} "
                f"no_reference saved={result.get('saved_levels')} "
                f"missing={result.get('missing_levels')} turns={result.get('cost', {}).get('turns')}"
            )
            continue
        summary = result["level_metrics"]["all_reference_levels"]
        print(
            f"{result['condition']:8s} {result['frame']:10s} "
            f"pred={summary['predicted_on_ref_count']}/{summary['reference_present_count']} "
            f"level_ok={summary['level_correct_rate_among_predicted']} "
            f"centroid={summary['mean_centroid_error_px']} "
            f"angle={summary['mean_angle_error_deg']} "
            f"lam%={summary['mean_lambda_abs_rel_error_pct']} "
            f"iou={summary['mean_iou']} "
            f"abstain={summary['abstention_rate']}"
        )


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    sub = parser.add_subparsers(dest="command", required=True)

    run_parser = sub.add_parser("run")
    run_parser.add_argument("--condition", choices=["baseline", "improved"], required=True)
    run_parser.add_argument("--frame", required=True)
    run_parser.add_argument("--model", default="glm-4.1v-thinking-flash")
    run_parser.add_argument("--api-url", default=API_URL)
    run_parser.add_argument("--max-turns", type=int, default=26)
    run_parser.add_argument("--max-tokens", type=int, default=1600)
    run_parser.add_argument("--temperature", type=float, default=0.0)
    run_parser.add_argument("--baseline-commit", default=DEFAULT_BASELINE_COMMIT)
    run_parser.add_argument("--api-key-env", default="BIGMODEL_API_KEY")
    run_parser.add_argument("--real-subject", type=Path, default=DEFAULT_REAL_ROOT / "0001")
    run_parser.add_argument("--clean-root", type=Path, default=DEFAULT_CLEAN_ROOT)
    run_parser.add_argument("--out-dir", type=Path, required=True)
    run_parser.add_argument("--prepare", action="store_true")
    run_parser.set_defaults(func=run_eval)

    eval_parser = sub.add_parser("evaluate")
    eval_parser.add_argument("--runs-root", type=Path, required=True)
    eval_parser.add_argument("--reference-root", type=Path, default=DEFAULT_REAL_ROOT)
    eval_parser.set_defaults(func=evaluate_all)

    args = parser.parse_args()
    args.func(args)


if __name__ == "__main__":
    main()
