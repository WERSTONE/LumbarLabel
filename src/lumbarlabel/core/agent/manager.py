"""Agent job lifecycle, conversation loop and history integration."""
from __future__ import annotations

import base64
import json
import logging
import os
from pathlib import Path
import shutil
import tempfile
import threading
import time
from typing import Any, Callable

from .. import mcp_ops
from ..models import VERTEBRAE
from ..store import normalize_repeat_id
from .config import (
    DEFAULT_TRACK_FRAMES,
    MAX_JOBS,
    MAX_TRACK_FRAMES,
    AgentConfig,
    ProviderError,
    _clamp_int,
    config_to_public,
    load_config,
    save_config,
)
from .jobs import AgentJob
from .preview import _pending_levels_for_frame
from .prompts import (
    _SYSTEM_PROMPT,
    _safe_error,
    _serialize_tool_result,
    _task_prompt,
)
from .provider import (
    OpenAICompatibleProvider,
    test_provider_connection,
)
from .toolbox import AgentToolbox
from .tools import (
    _TOOL_TITLES,
    _WRITE_TOOLS,
    _tool_event_detail,
)

logger = logging.getLogger("lumbarlabel.agent")
_TASKS = {"annotate_vertebra", "annotate_frame", "review", "track_frames"}


def _track_steps_per_frame(config: "AgentConfig") -> int:
    return max(2, min(int(config.max_steps), 5))


class AgentManager:
    def __init__(
        self,
        data_root: str | Path,
        *,
        mutation_lock: threading.Lock | None = None,
        history_callback: Callable[[Path, str, dict[Path, bytes | None]], Any] | None = None,
        provider_factory: Callable[[AgentConfig], Any] | None = None,
        config_path: Path | None = None,
    ) -> None:
        self.data_root = Path(data_root).expanduser().resolve()
        self.mutation_lock = mutation_lock or threading.Lock()
        self.history_callback = history_callback
        self.provider_factory = provider_factory or (
            lambda config: OpenAICompatibleProvider(config)
        )
        self.config_path = config_path
        self._jobs_lock = threading.Lock()
        self._jobs: dict[str, AgentJob] = {}
        self._threads: dict[str, threading.Thread] = {}

    # -- config --------------------------------------------------------------
    def config(self) -> AgentConfig:
        return load_config(self.config_path)

    def public_config(self) -> dict[str, Any]:
        return config_to_public(self.config())

    def update_config(self, updates: dict[str, Any]) -> dict[str, Any]:
        save_config(updates, self.config_path)
        return self.public_config()

    def test_connection(self, overrides: dict[str, Any] | None = None) -> dict[str, Any]:
        return test_provider_connection(self.config(), overrides or {})

    # -- jobs ----------------------------------------------------------------
    def active_job_for_subject(
        self, subject: str, *, root: str | Path | None = None
    ) -> dict[str, Any] | None:
        target_root = Path(root).resolve() if root is not None else None
        with self._jobs_lock:
            for job in self._jobs.values():
                if job.subject != subject or job.status not in {"queued", "running"}:
                    continue
                if (
                    target_root is not None
                    and job.subject_root is not None
                    and Path(job.subject_root).resolve() != target_root
                ):
                    continue
                return job.snapshot()
        return None

    def cancel_active_jobs(self) -> None:
        """Request cancellation for every queued/running job."""
        with self._jobs_lock:
            jobs = list(self._jobs.values())
        for job in jobs:
            with job.lock:
                if job.status in {"queued", "running"}:
                    job.cancel_requested = True
                    job.cancel_event.set()
                    if job.status == "queued":
                        job.status = "cancelled"
                        job.finished_at = time.time()
                        job.error = "已取消"

    def start_job(
        self,
        payload: dict[str, Any],
        *,
        retry_of: str | None = None,
    ) -> dict[str, Any]:
        config = self.config()
        if not config.enabled:
            raise ValueError("AI 助手未启用，请先在设置中启用")
        if not config.base_url or not config.model:
            raise ValueError("AI 助手尚未配置模型和服务地址")
        subject = str(payload.get("subject") or "")
        series = str(payload.get("series") or "")
        frame = str(payload.get("frame") or "")
        task = str(payload.get("task") or "")
        vertebra = payload.get("vertebra")
        repeat = payload.get("repeat")
        if task not in _TASKS:
            raise ValueError(f"unknown agent task: {task!r}")
        if task == "annotate_vertebra":
            if not vertebra or str(vertebra) not in VERTEBRAE:
                raise ValueError("annotate_vertebra requires a valid vertebra")
            vertebra = str(vertebra)
        else:
            vertebra = None
        root = mcp_ops.resolve_subject(subject, self.data_root)
        entry = mcp_ops._resolve_series(root, series)
        image_path = mcp_ops._resolve_frame(entry, frame)
        repeat_id = normalize_repeat_id(repeat, label="repeat")
        target_frames: list[str] = []
        frame_count = 1
        max_steps = config.max_steps
        stored_frame_count: Any = payload.get("frame_count")
        if task == "review":
            max_steps = min(config.max_steps, 4)
        if task == "track_frames":
            if repeat_id:
                raise ValueError("盲标副本内不支持批量跟踪")
            requested = _clamp_int(
                payload.get("frame_count"), 1, MAX_TRACK_FRAMES, DEFAULT_TRACK_FRAMES
            )
            stored_frame_count = requested
            index = entry.images.index(image_path)
            target_images = entry.images[index + 1 : index + 1 + requested]
            if not target_images:
                raise ValueError("当前帧之后没有可跟踪的帧")
            target_frames = [item.name for item in target_images]
            frame_count = len(target_frames)
            max_steps = _track_steps_per_frame(config) * frame_count
        job = AgentJob(
            id=f"agent_{int(time.time() * 1000)}_{os.urandom(3).hex()}",
            subject=root.name,
            series=entry.name,
            frame=image_path.name,
            repeat=repeat_id,
            task=task,
            vertebra=vertebra,
            created_at=time.time(),
            max_steps=max_steps,
            frame_count=frame_count,
            target_frames=target_frames,
            subject_root=root.resolve(),
            request_payload={
                "subject": root.name,
                "series": entry.name,
                "frame": image_path.name,
                "task": task,
                "vertebra": vertebra,
                "repeat": repeat_id,
                "frame_count": stored_frame_count,
            },
            retry_of=retry_of,
        )
        with self._jobs_lock:
            for existing in self._jobs.values():
                if existing.subject != root.name or existing.status not in {"queued", "running"}:
                    continue
                if (
                    existing.subject_root is not None
                    and Path(existing.subject_root).resolve() != root.resolve()
                ):
                    continue
                raise RuntimeError("该对象已有 AI 助手任务正在运行")
            self._jobs[job.id] = job
            self._prune_jobs_locked()
        thread = threading.Thread(
            target=self._run_job,
            args=(job, config),
            name=f"agent-{job.id}",
            daemon=True,
        )
        with self._jobs_lock:
            self._threads[job.id] = thread
        thread.start()
        return job.snapshot()

    def retry_job(self, job_id: str) -> dict[str, Any] | None:
        with self._jobs_lock:
            job = self._jobs.get(job_id)
        if job is None:
            return None
        with job.lock:
            if job.status in {"queued", "running"}:
                raise RuntimeError("该任务仍在运行，无法重试")
            if job.request_payload:
                payload = dict(job.request_payload)
            else:
                payload = {
                    "subject": job.subject,
                    "series": job.series,
                    "frame": job.frame,
                    "task": job.task,
                    "vertebra": job.vertebra,
                    "repeat": job.repeat,
                    "frame_count": job.frame_count,
                }
        return self.start_job(payload, retry_of=job_id)

    def list_jobs(
        self,
        *,
        subject: str | None = None,
        limit: int = 20,
    ) -> list[dict[str, Any]]:
        limit = _clamp_int(limit, 1, 50, 20)
        with self._jobs_lock:
            jobs = list(self._jobs.values())
        if subject:
            jobs = [job for job in jobs if job.subject == subject]
        jobs.sort(key=lambda job: job.created_at, reverse=True)
        return [job.snapshot() for job in jobs[:limit]]

    def get_job(self, job_id: str, *, after: int = 0) -> dict[str, Any] | None:
        with self._jobs_lock:
            job = self._jobs.get(job_id)
        if job is None:
            return None
        return job.snapshot(after=max(0, int(after)))

    def get_preview(self, job_id: str) -> bytes | None:
        with self._jobs_lock:
            job = self._jobs.get(job_id)
        if job is None:
            return None
        with job.lock:
            return job.preview_bytes

    def cancel_job(self, job_id: str) -> dict[str, Any] | None:
        with self._jobs_lock:
            job = self._jobs.get(job_id)
        if job is None:
            return None
        with job.lock:
            if job.status in {"queued", "running"}:
                job.cancel_requested = True
                job.cancel_event.set()
                if job.status == "queued":
                    job.status = "cancelled"
                    job.finished_at = time.time()
                    job.error = "已取消"
        return job.snapshot()

    def _prune_jobs_locked(self) -> None:
        if len(self._jobs) <= MAX_JOBS:
            return
        finished = [
            job for job in self._jobs.values()
            if job.status not in {"queued", "running"}
        ]
        finished.sort(key=lambda job: job.finished_at or job.created_at)
        while len(self._jobs) > MAX_JOBS and finished:
            victim = finished.pop(0)
            self._jobs.pop(victim.id, None)
            self._threads.pop(victim.id, None)

    def shutdown(self) -> None:
        with self._jobs_lock:
            jobs = list(self._jobs.values())
            threads = list(self._threads.values())
        for job in jobs:
            with job.lock:
                job.cancel_requested = True
                job.cancel_event.set()
        for thread in threads:
            if thread.is_alive():
                thread.join(timeout=2.0)

    # -- runner --------------------------------------------------------------
    def _run_conversation(
        self,
        provider: Any,
        job: AgentJob,
        config: AgentConfig,
        toolbox: AgentToolbox,
        messages: list[dict[str, Any]],
        *,
        max_steps: int,
        frame_label: str = "",
    ) -> tuple[str, str, bool]:
        tools = toolbox.tool_schemas()
        final_message = ""
        exhausted = False
        failed_signatures: dict[str, int] = {}
        steps = max(2, int(max_steps))
        for _step in range(1, steps + 1):
            if job.cancel_event.is_set():
                return final_message, "cancelled", exhausted
            with job.lock:
                job.step += 1
            assistant, usage = provider.chat(
                messages,
                tools,
                timeout=float(config.timeout_s),
            )
            with job.lock:
                total = job.result["usage"]
                total["prompt_tokens"] = int(total.get("prompt_tokens", 0)) + int(
                    usage.get("prompt_tokens", 0)
                )
                total["completion_tokens"] = int(
                    total.get("completion_tokens", 0)
                ) + int(usage.get("completion_tokens", 0))
                total["total_tokens"] = int(total.get("total_tokens", 0)) + int(
                    usage.get("total_tokens", 0)
                )
            if job.cancel_event.is_set():
                return final_message, "cancelled", exhausted
            messages.append(assistant)
            tool_calls = assistant.get("tool_calls") or []
            if not tool_calls:
                final_message = str(assistant.get("content") or "").strip()
                break
            for call in tool_calls:
                if job.cancel_event.is_set():
                    return final_message, "cancelled", exhausted
                function = call.get("function") if isinstance(call.get("function"), dict) else {}
                name = str(function.get("name") or "")
                raw_args = function.get("arguments", "{}")
                try:
                    args = json.loads(raw_args) if isinstance(raw_args, str) else raw_args
                except json.JSONDecodeError:
                    args = None
                event = job.add_event(
                    "tool",
                    _TOOL_TITLES.get(name, name or "工具调用"),
                    name=name,
                    detail="",
                    status="running",
                )
                event_seq = int(event["seq"])
                if not isinstance(args, dict):
                    message = "invalid tool arguments JSON"
                    job.update_event(event_seq, status="error", detail=message)
                    messages.append(
                        {
                            "role": "tool",
                            "tool_call_id": call.get("id", ""),
                            "name": name,
                            "content": json.dumps({"error": message}, ensure_ascii=False),
                        }
                    )
                    continue
                detail = _tool_event_detail(name, args)
                if frame_label:
                    detail = f"{frame_label} · {detail}" if detail else frame_label
                if detail:
                    job.update_event(event_seq, detail=detail)
                try:
                    if name in _WRITE_TOOLS:
                        with self.mutation_lock:
                            self._capture_write_history(toolbox)
                            result, images = toolbox.execute(name, args)
                    else:
                        result, images = toolbox.execute(name, args)
                except Exception as exc:  # tool errors go back to model
                    message = _safe_error(exc, config.api_key)
                    job.update_event(event_seq, status="error", detail=message)
                    lowered = message.lower()
                    if "confirmed" in lowered or "已确认" in message:
                        job.add_warning(f"已确认记录未覆盖：{message}")
                    elif "manual draft" in lowered or "人工草稿" in message:
                        job.add_warning(f"人工草稿未覆盖：{message}")
                    signature = f"{name}:{json.dumps(args, ensure_ascii=False, sort_keys=True)}"
                    failed_signatures[signature] = failed_signatures.get(signature, 0) + 1
                    if failed_signatures[signature] >= 3:
                        prefix = f"{frame_label}：" if frame_label else ""
                        job.add_warning(
                            prefix + f"模型重复调用无效工具 {name}，已停止该任务"
                        )
                        return (
                            f"工具调用失败：{message}",
                            "completed",
                            exhausted,
                        )
                    messages.append(
                        {
                            "role": "tool",
                            "tool_call_id": call.get("id", ""),
                            "name": name,
                            "content": json.dumps({"error": message}, ensure_ascii=False),
                        }
                    )
                    continue
                job.update_event(event_seq, status="done")
                if toolbox.latest_preview:
                    job.set_preview(toolbox.latest_preview)
                    toolbox.latest_preview = None
                text_result = _serialize_tool_result(result)
                messages.append(
                    {
                        "role": "tool",
                        "tool_call_id": call.get("id", ""),
                        "name": name,
                        "content": text_result,
                    }
                )
                if images:
                    parts: list[dict[str, Any]] = [
                        {
                            "type": "text",
                            "text": f"Rendered image from {name}. Inspect visible evidence before acting.",
                        }
                    ]
                    for image_bytes in images[:2]:
                        encoded = base64.b64encode(image_bytes).decode("ascii")
                        parts.append(
                            {
                                "type": "image_url",
                                "image_url": {
                                    "url": f"data:image/png;base64,{encoded}",
                                    "detail": "auto",
                                },
                            }
                        )
                    messages.append({"role": "user", "content": parts})
            if toolbox.write_complete:
                return (
                    toolbox.last_write_summary or "已完成写入",
                    "completed",
                    exhausted,
                )
        else:
            exhausted = True
            with job.lock:
                job.step_limit_reached = True
            final_message = final_message or "已达到最大步骤上限"
            prefix = f"{frame_label}：" if frame_label else ""
            job.add_warning(prefix + "已达到最大步骤上限，结果可能不完整")
        return final_message, "completed", exhausted

    def _run_job(self, job: AgentJob, config: AgentConfig) -> None:
        workdir = Path(tempfile.mkdtemp(prefix="lumbarlabel_agent_"))
        toolboxes: list[AgentToolbox] = []
        frame_summaries: list[dict[str, Any]] = []
        status = "completed"
        error: str | None = None
        try:
            with job.lock:
                if job.cancel_event.is_set():
                    job.status = "cancelled"
                    job.finished_at = time.time()
                    job.error = "已取消"
                    status = "cancelled"
                    error = "已取消"
                    return
                job.status = "running"
                job.started_at = time.time()
            provider = self.provider_factory(config)
            if hasattr(provider, "cancel_event"):
                provider.cancel_event = job.cancel_event
            if job.task == "track_frames":
                frames = list(job.target_frames)
                bound_root = Path(job.subject_root).resolve() if job.subject_root is not None else self.data_root
                per_frame_steps = _track_steps_per_frame(config)
                for frame_name in frames:
                    if job.cancel_event.is_set():
                        status = "cancelled"
                        error = "已取消"
                        break
                    pending, _skip_reason = _pending_levels_for_frame(
                        bound_root.name,
                        job.series,
                        frame_name,
                        bound_root.parent,
                    )
                    if not pending:
                        job.add_event(
                            "status",
                            f"跳过 {frame_name}",
                            detail="无待标注模板/已记录",
                            status="done",
                        )
                        frame_summaries.append(
                            {
                                "frame": frame_name,
                                "pending": [],
                                "drafts": 0,
                                "missing": 0,
                                "skipped": True,
                            }
                        )
                        with job.lock:
                            job.result["frames"] = [dict(item) for item in frame_summaries]
                        continue
                    toolbox = AgentToolbox(
                        manager=self,
                        job=job,
                        config=config,
                        workdir=workdir,
                        frame_name=frame_name,
                        allowed_vertebrae=set(pending),
                    )
                    toolboxes.append(toolbox)
                    messages: list[dict[str, Any]] = [
                        {"role": "system", "content": _SYSTEM_PROMPT},
                        {
                            "role": "user",
                            "content": _task_prompt(
                                job, frame=frame_name, pending=pending
                            ),
                        },
                    ]
                    _final, conv_status, exhausted = self._run_conversation(
                        provider,
                        job,
                        config,
                        toolbox,
                        messages,
                        max_steps=per_frame_steps,
                        frame_label=frame_name,
                    )
                    frame_summaries.append(
                        {
                            "frame": frame_name,
                            "pending": pending,
                            "drafts": len(toolbox.drafts),
                            "missing": len(toolbox.missing),
                            "skipped": False,
                        }
                    )
                    with job.lock:
                        job.result["frames"] = [dict(item) for item in frame_summaries]
                    if conv_status == "cancelled":
                        status = "cancelled"
                        error = "已取消"
                        break
                    if exhausted:
                        break
                if status == "completed":
                    total_drafts = sum(len(tb.drafts) for tb in toolboxes)
                    total_missing = sum(len(tb.missing) for tb in toolboxes)
                    processed = len(frame_summaries)
                    message = f"已处理 {processed}/{len(frames)} 帧：草稿 {total_drafts}"
                    if total_missing:
                        message += f" · 缺失 {total_missing}"
                    with job.lock:
                        job.result["drafts"] = [
                            dict(item) for tb in toolboxes for item in tb.drafts
                        ]
                        job.result["missing"] = [
                            dict(item) for tb in toolboxes for item in tb.missing
                        ]
                        job.result["message"] = message
            else:
                toolbox = AgentToolbox(
                    manager=self,
                    job=job,
                    config=config,
                    workdir=workdir,
                )
                toolboxes.append(toolbox)
                messages = [
                    {"role": "system", "content": _SYSTEM_PROMPT},
                    {"role": "user", "content": _task_prompt(job)},
                ]
                final_message, conv_status, _exhausted = self._run_conversation(
                    provider,
                    job,
                    config,
                    toolbox,
                    messages,
                    max_steps=job.max_steps,
                )
                if conv_status == "cancelled":
                    status = "cancelled"
                    error = "已取消"
                elif not final_message:
                    final_message = (
                        "已生成草稿"
                        if (toolbox.drafts or toolbox.missing)
                        else "未执行任何写入"
                    )
                with job.lock:
                    job.result["drafts"] = [dict(item) for item in toolbox.drafts]
                    job.result["missing"] = [dict(item) for item in toolbox.missing]
                    job.result["message"] = final_message
        except ProviderError as exc:
            if job.cancel_event.is_set():
                status = "cancelled"
                error = "已取消"
            else:
                status = "failed"
                error = _safe_error(exc, config.api_key)
        except Exception as exc:  # noqa: BLE001 - surfaced to UI
            if job.cancel_event.is_set():
                status = "cancelled"
                error = "已取消"
            else:
                status = "failed"
                error = _safe_error(exc, config.api_key)
                logger.exception("agent job failed: %s", job.id)
        finally:
            history_before: dict[Path, bytes | None] = {}
            drafts_all: list[dict[str, Any]] = []
            missing_all: list[dict[str, Any]] = []
            wrote_any = False
            root_ref: Path | None = None
            for tb in toolboxes:
                root_ref = tb.root
                for path, data in tb.history_before.items():
                    history_before.setdefault(path, data)
                drafts_all.extend(tb.drafts)
                missing_all.extend(tb.missing)
                wrote_any = wrote_any or tb.wrote
            if toolboxes:
                with job.lock:
                    job.result["drafts"] = [dict(item) for item in drafts_all]
                    job.result["missing"] = [dict(item) for item in missing_all]
                    if job.task == "track_frames":
                        job.result["frames"] = [
                            dict(item) for item in frame_summaries
                        ]
            if wrote_any and history_before and root_ref is not None:
                if job.task == "track_frames":
                    label = "Agent：批量跟踪草稿"
                elif job.task == "annotate_vertebra" and job.vertebra:
                    label = f"Agent：{job.vertebra} 草稿"
                else:
                    label = "Agent：草稿"
                try:
                    if self.history_callback is not None:
                        with self.mutation_lock:
                            self.history_callback(root_ref, label, history_before)
                        with job.lock:
                            job.result["history_recorded"] = True
                            job.result["history_label"] = label
                    else:
                        with job.lock:
                            job.result["history_recorded"] = False
                except Exception as exc:  # noqa: BLE001
                    logger.warning("agent history record failed: %s", exc)
                    job.add_warning(f"无法记录撤销历史：{_safe_error(exc, config.api_key)}")
            shutil.rmtree(workdir, ignore_errors=True)
            with job.lock:
                job.status = status
                job.finished_at = time.time()
                job.error = error

    def _capture_write_history(self, toolbox: AgentToolbox) -> None:
        path = toolbox._write_target_path()
        if path not in toolbox.history_before:
            toolbox.history_before[path] = path.read_bytes() if path.exists() else None
