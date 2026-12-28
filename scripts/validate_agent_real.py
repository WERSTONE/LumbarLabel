"""Validate the built-in agent against a real OpenAI-compatible vision model.

Uses only a temporary synthetic subject (never touches real patient data).
Requires an enabled/configured endpoint via environment variables or the local
agent config (see docs/agent.md). API keys are never accepted on the CLI and
never printed.

Run:
    uv run python scripts/validate_agent_real.py
    uv run python scripts/validate_agent_real.py --base-url http://127.0.0.1:11434/v1 --model qwen2.5vl
    uv run python scripts/validate_agent_real.py --frames 2 --timeout 300
"""
from __future__ import annotations

import argparse
import json
import os
import shutil
import sys
import tempfile
import time
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "src"))

import numpy as np
from PIL import Image

from lumbarlabel.core.agent import AgentManager, load_config
from lumbarlabel.core.models import Measurement, Template, Transform
from lumbarlabel.core.session import Session
from lumbarlabel.core.store import scan_subject


def _make_subject(root: Path) -> Path:
    subject = root / "SYNTH_AGENT"
    series = subject / "高剂量X线"
    series.mkdir(parents=True, exist_ok=True)
    h, w = 480, 640
    yy, xx = np.mgrid[0:h, 0:w]
    for index, name in enumerate(["R01.jpg", "R02.jpg", "R03.jpg"]):
        rng = np.random.default_rng(100 + index)
        base = 35 + 18 * np.sin(xx / 45.0) * np.cos(yy / 55.0)
        for j, (cx, cy, bw, bh) in enumerate(
            [(300, 140, 95, 55), (305, 245, 100, 60), (315, 355, 105, 65)]
        ):
            mask = ((xx - cx) / bw) ** 2 + ((yy - cy) / bh) ** 2 < 1
            base[mask] += 95 + 10 * np.sin(xx[mask] / 8 + j)
        base += rng.normal(0, 8, size=base.shape)
        Image.fromarray(np.clip(base, 0, 255).astype(np.uint8), "L").save(
            series / name, quality=88
        )
    session = Session(subject)
    for level, cy in (("L1", 140), ("L2", 245)):
        points = [
            [300 - 55, cy - 28],
            [300 + 55, cy - 28],
            [300 + 66, cy],
            [300 + 55, cy + 30],
            [300 - 55, cy + 30],
            [300 - 66, cy],
        ]
        template = Template.build(level, points, [0, 1, 2], "高剂量X线/R01.jpg")
        session.save_template(template)
    session.open_image(series / "R01.jpg", w, h)
    anchor_template = session.template("L1")
    assert anchor_template is not None
    anchor = Measurement.from_template(
        anchor_template, Transform(cx=300, cy=140, lam=0.85, phi_deg=0)
    )
    anchor.review_state = "confirmed"
    anchor.source = "human"
    session.add_measurement(anchor)
    return subject


def _wait_job(manager: AgentManager, job_id: str, timeout: float) -> dict:
    deadline = time.time() + timeout
    last_step = -1
    while time.time() < deadline:
        snapshot = manager.get_job(job_id)
        if snapshot is None:
            raise RuntimeError(f"job disappeared: {job_id}")
        step_key = (snapshot["status"], snapshot["step"], len(snapshot["events"]))
        if last_step != step_key:
            last_step = step_key
            print(
                f"  ... {snapshot['status']} step={snapshot['step']}/{snapshot['max_steps']} "
                f"events={len(snapshot['events'])}",
                flush=True,
            )
        if snapshot["status"] not in {"queued", "running"}:
            return snapshot
        time.sleep(0.6)
    manager.cancel_job(job_id)
    raise TimeoutError(f"job timed out after {timeout:.0f}s: {job_id}")


def _run_with_retry(manager: AgentManager, payload: dict, timeout: float, *, retries: int = 2) -> dict:
    last: dict | None = None
    for attempt in range(retries + 1):
        started = manager.start_job(payload)
        done = _wait_job(manager, started["id"], timeout)
        last = done
        error = str(done.get("error") or "")
        if done.get("status") == "completed":
            return done
        if attempt < retries and ("过于频繁" in error or "额度不足" in error or "429" in error):
            print(f"  rate limited; retrying job after 15s ({attempt + 1}/{retries})", flush=True)
            time.sleep(15.0)
            continue
        return done
    assert last is not None
    return last


def _summary(snapshot: dict) -> dict:
    result = snapshot.get("result", {})
    return {
        "id": snapshot["id"],
        "task": snapshot["task"],
        "frame": snapshot["frame"],
        "target_frames": snapshot.get("target_frames", []),
        "status": snapshot["status"],
        "error": snapshot.get("error"),
        "message": result.get("message"),
        "drafts": [
            {
                "frame": item.get("frame"),
                "vertebra": item.get("vertebra"),
                "review_state": item.get("review_state"),
                "source": item.get("source"),
                "angle_deg": item.get("angle_deg"),
                "lam": item.get("lam"),
            }
            for item in result.get("drafts", [])
        ],
        "missing": result.get("missing", []),
        "warnings": result.get("warnings", []),
        "frames": result.get("frames", []),
        "usage": result.get("usage", {}),
        "history_recorded": result.get("history_recorded"),
        "history_label": result.get("history_label"),
        "events": [
            {
                "title": event.get("title"),
                "detail": event.get("detail"),
                "status": event.get("status"),
            }
            for event in snapshot.get("events", [])
        ],
    }


def _snapshot_annotation_files(subject: Path) -> dict[str, bytes]:
    anno = subject / ".anno"
    if not anno.exists():
        return {}
    return {
        str(path.relative_to(anno)): path.read_bytes()
        for path in sorted(anno.rglob("*"))
        if path.is_file()
    }


def main(argv: list[str] | None = None) -> int:
    for stream in (sys.stdout, sys.stderr):
        try:
            stream.reconfigure(encoding="utf-8", errors="replace")
        except (AttributeError, OSError):
            pass
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--base-url", default=None)
    parser.add_argument("--model", default=None)
    parser.add_argument("--frames", type=int, default=2, help="track_frames count (1-10)")
    parser.add_argument("--timeout", type=float, default=600.0, help="per-job timeout seconds")
    parser.add_argument("--delay", type=float, default=3.0, help="pause between jobs (seconds)")
    parser.add_argument("--keep", action="store_true", help="keep temp synthetic data")
    args = parser.parse_args(argv)

    if args.base_url:
        os.environ["LUMBARLABEL_AGENT_BASE_URL"] = args.base_url
    if args.model:
        os.environ["LUMBARLABEL_AGENT_MODEL"] = args.model
    os.environ["LUMBARLABEL_AGENT_ENABLED"] = "1"
    config = load_config()
    if not config.base_url or not config.model:
        print(
            "No real model configured. Set LUMBARLABEL_AGENT_BASE_URL / "
            "LUMBARLABEL_AGENT_MODEL / LUMBARLABEL_AGENT_API_KEY or use --base-url/--model, "
            "or configure the assistant in Settings.",
            file=sys.stderr,
        )
        return 2

    temp_root = Path(tempfile.mkdtemp(prefix="lumbarlabel_agent_real_"))
    subject = _make_subject(temp_root)
    report: dict = {
        "base_url": config.base_url,
        "model": config.model,
        "api_key_configured": bool(config.api_key),
        "ok": True,
        "jobs": [],
        "safety": {},
        "capabilities": {},
    }
    manager = AgentManager(
        temp_root,
        config_path=None,
        history_callback=lambda root, label, before: None,
    )
    try:
        print(f"Endpoint: {config.base_url}  Model: {config.model}", flush=True)
        test_result = manager.test_connection()
        report["test_connection"] = test_result
        print(f"test_connection: {json.dumps(test_result, ensure_ascii=False)}", flush=True)

        # 1) review must be read-only
        before_review = _snapshot_annotation_files(subject)
        review = _run_with_retry(
            manager,
            {
                "subject": "SYNTH_AGENT",
                "series": "高剂量X线",
                "frame": "R01.jpg",
                "task": "review",
            },
            args.timeout,
        )
        after_review = _snapshot_annotation_files(subject)
        report["jobs"].append(_summary(review))
        review_read_only = before_review == after_review
        report["safety"]["review_read_only"] = review_read_only
        if review["status"] != "completed":
            report["ok"] = False
        if not review_read_only:
            report["ok"] = False
        if args.delay > 0:
            time.sleep(args.delay)

        # 2) annotate a non-confirmed level (L2) on R01
        annotate = _run_with_retry(
            manager,
            {
                "subject": "SYNTH_AGENT",
                "series": "高剂量X线",
                "frame": "R01.jpg",
                "task": "annotate_vertebra",
                "vertebra": "L2",
            },
            args.timeout,
        )
        report["jobs"].append(_summary(annotate))
        if annotate["status"] != "completed":
            report["ok"] = False
        if args.delay > 0:
            time.sleep(args.delay)

        # 3) batch track subsequent frames
        track = _run_with_retry(
            manager,
            {
                "subject": "SYNTH_AGENT",
                "series": "高剂量X线",
                "frame": "R01.jpg",
                "task": "track_frames",
                "frame_count": max(1, min(10, int(args.frames))),
            },
            args.timeout,
        )
        report["jobs"].append(_summary(track))
        if track["status"] != "completed":
            report["ok"] = False

        # Safety assertions across all jobs
        session = Session(subject)
        r01 = session.store.load_frame(subject / "高剂量X线" / "R01.jpg", 640, 480)
        anchor = r01.vertebrae.get("L1")
        confirmed_kept = bool(
            anchor
            and anchor.review_state == "confirmed"
            and anchor.source == "human"
        )
        report["safety"]["confirmed_anchor_kept"] = confirmed_kept
        if not confirmed_kept:
            report["ok"] = False

        drafts_only = True
        for snapshot in (review, annotate, track):
            for item in snapshot.get("result", {}).get("drafts", []):
                if item.get("review_state") != "draft" or item.get("source") != "llm":
                    drafts_only = False
            for item in snapshot.get("result", {}).get("missing", []):
                if item.get("review_state") != "draft" or item.get("source") != "llm":
                    drafts_only = False
        report["safety"]["all_writes_draft_llm"] = drafts_only
        if not drafts_only:
            report["ok"] = False

        write_tool_names = {"save_draft", "save_drafts", "mark_missing"}
        review_no_write_events = all(
            event.get("name") not in write_tool_names
            for event in review.get("events", [])
        )
        review_clean = (
            not review.get("result", {}).get("drafts")
            and not review.get("result", {}).get("missing")
            and review_no_write_events
        )
        report["safety"]["review_no_writes"] = review_clean
        if not review_clean:
            report["ok"] = False

        track_frames = {
            item.name for item in scan_subject(subject)[0].images
        }
        track_scope_ok = all(
            item.get("frame") in {"R02.jpg", "R03.jpg"}
            for item in track.get("result", {}).get("drafts", [])
            + track.get("result", {}).get("missing", [])
        ) and set(track.get("target_frames", [])).issubset(track_frames)
        report["safety"]["track_scope_only_subsequent"] = track_scope_ok
        if not track_scope_ok:
            report["ok"] = False
        track_writes = len(track.get("result", {}).get("drafts", [])) + len(
            track.get("result", {}).get("missing", [])
        )
        report["capabilities"]["track_writes"] = track_writes
        if track["status"] == "completed" and track_writes == 0:
            report["ok"] = False
            report["warnings"] = report.get("warnings", []) + [
                "批量跟踪未产生任何草稿或缺失草稿"
            ]

        tool_activity = {
            "review_events": len(review.get("events", [])),
            "annotate_events": len(annotate.get("events", [])),
            "track_events": len(track.get("events", [])),
        }
        report["capabilities"]["tool_activity"] = tool_activity
        tool_calling_ok = (
            tool_activity["annotate_events"] > 0
            and tool_activity["track_events"] > 0
        )
        report["capabilities"]["tool_calling_ok"] = tool_calling_ok
        if not tool_calling_ok:
            report["ok"] = False
            report["warnings"] = [
                "模型未在标注/跟踪任务中调用任何工具；请确认该模型支持 function/tool calling 与图像输入"
            ]

        print("\n=== VALIDATION REPORT ===")
        print(json.dumps(report, ensure_ascii=False, indent=2))
        return 0 if report["ok"] else 1
    except Exception as exc:  # noqa: BLE001
        report["ok"] = False
        report["exception"] = f"{type(exc).__name__}: {exc}"
        print("\n=== VALIDATION REPORT ===")
        print(json.dumps(report, ensure_ascii=False, indent=2))
        return 1
    finally:
        manager.shutdown()
        if args.keep:
            print(f"kept synthetic data: {subject}")
        else:
            shutil.rmtree(temp_root, ignore_errors=True)


if __name__ == "__main__":
    raise SystemExit(main())
