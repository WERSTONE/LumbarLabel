"""In-memory job state and event log for the annotation agent."""
from __future__ import annotations

from dataclasses import dataclass, field
from pathlib import Path
import threading
import time
from typing import Any

@dataclass
class AgentJob:
    id: str
    subject: str
    series: str
    frame: str
    repeat: str | None
    task: str
    vertebra: str | None
    created_at: float
    max_steps: int
    frame_count: int = 1
    subject_root: Path | None = field(default=None, repr=False)
    request_payload: dict[str, Any] = field(default_factory=dict, repr=False)
    retry_of: str | None = None
    target_frames: list[str] = field(default_factory=list)
    status: str = "queued"
    started_at: float | None = None
    finished_at: float | None = None
    step: int = 0
    events: list[dict[str, Any]] = field(default_factory=list)
    result: dict[str, Any] = field(default_factory=lambda: {
        "drafts": [],
        "missing": [],
        "warnings": [],
        "message": "",
        "usage": {"prompt_tokens": 0, "completion_tokens": 0, "total_tokens": 0},
        "history_recorded": False,
        "history_label": None,
        "frames": [],
    })
    error: str | None = None
    cancel_requested: bool = False
    step_limit_reached: bool = False
    preview_bytes: bytes | None = None
    preview_version: int = 0
    lock: threading.Lock = field(default_factory=threading.Lock, repr=False)
    cancel_event: threading.Event = field(default_factory=threading.Event, repr=False)
    seq: int = 0

    def add_event(
        self,
        kind: str,
        title: str,
        *,
        name: str = "",
        detail: str = "",
        status: str = "done",
    ) -> dict[str, Any]:
        with self.lock:
            self.seq += 1
            event = {
                "seq": self.seq,
                "kind": kind,
                "name": name,
                "title": title,
                "detail": detail,
                "status": status,
                "time": time.time(),
            }
            self.events.append(event)
            if len(self.events) > 120:
                del self.events[: len(self.events) - 120]
            return event

    def update_event(
        self,
        seq: int,
        *,
        status: str | None = None,
        detail: str | None = None,
    ) -> None:
        with self.lock:
            for event in reversed(self.events):
                if event.get("seq") == seq:
                    if status is not None:
                        event["status"] = status
                    if detail is not None:
                        event["detail"] = detail
                    break

    def add_warning(self, message: str) -> None:
        text = str(message).strip()
        if not text:
            return
        with self.lock:
            if text not in self.result["warnings"]:
                self.result["warnings"].append(text)

    def set_preview(self, data: bytes | None) -> None:
        if not data:
            return
        with self.lock:
            self.preview_bytes = data
            self.preview_version += 1

    def snapshot(self, after: int = 0) -> dict[str, Any]:
        with self.lock:
            events = [dict(event) for event in self.events if event["seq"] > after]
            payload = {
                "id": self.id,
                "subject": self.subject,
                "series": self.series,
                "frame": self.frame,
                "repeat": self.repeat,
                "task": self.task,
                "vertebra": self.vertebra,
                "frame_count": self.frame_count,
                "retry_of": self.retry_of,
                "target_frames": list(self.target_frames),
                "status": self.status,
                "created_at": self.created_at,
                "started_at": self.started_at,
                "finished_at": self.finished_at,
                "step": self.step,
                "max_steps": self.max_steps,
                "step_limit_reached": self.step_limit_reached,
                "cancel_requested": self.cancel_requested,
                "progress": 1.0 if self.status in {"completed", "failed", "cancelled"} else (
                    min(0.95, max(0.05, self.step / max(1, self.max_steps)))
                ),
                "events": events,
                "next_seq": self.seq,
                "result": {
                    **self.result,
                    "drafts": [dict(item) for item in self.result.get("drafts", [])],
                    "missing": [dict(item) for item in self.result.get("missing", [])],
                    "warnings": list(self.result.get("warnings", [])),
                    "usage": dict(self.result.get("usage", {})),
                    "frames": [dict(item) for item in self.result.get("frames", [])],
                },
                "error": self.error,
                "preview_version": self.preview_version,
                "has_preview": bool(self.preview_bytes),
            }
            return payload
