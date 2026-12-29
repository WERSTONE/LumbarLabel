"""Whitelisted tool execution bound to a single agent job scope."""
from __future__ import annotations

from pathlib import Path
from typing import Any

from PIL import Image

from .. import mcp_ops
from ..imaging import load_gray
from ..models import MissingRecord, VERTEBRAE, frame_status
from ..session import Session
from .config import AgentConfig, _clamp_int
from .jobs import AgentJob
from .tools import (
    _READ_ONLY_TOOLS,
    _REVIEW_TOOLS,
    _TOOL_DEFS,
    _WRITE_TOOLS,
    _compact_meta,
)

class AgentToolbox:
    """Executes whitelisted tools bound to one job scope."""

    def __init__(
        self,
        *,
        manager: "AgentManager",
        job: AgentJob,
        config: AgentConfig,
        workdir: Path,
        frame_name: str | None = None,
        allowed_vertebrae: set[str] | None = None,
    ) -> None:
        self.manager = manager
        self.job = job
        self.config = config
        self.workdir = Path(workdir)
        self.workdir.mkdir(parents=True, exist_ok=True)
        self.root = mcp_ops.resolve_subject(job.subject, manager.data_root)
        self.data_root = str(self.root.parent)
        self.subject_name = self.root.name
        entry = mcp_ops._resolve_series(self.root, job.series)
        self.entry = entry
        self.series_name = entry.name
        self.image_path = mcp_ops._resolve_frame(entry, frame_name or job.frame)
        self.frame_name = self.image_path.name
        self.repeat = job.repeat
        with Image.open(self.image_path) as image:
            self.width, self.height = image.size
        self.task = "annotate_frame" if job.task == "track_frames" else job.task
        self.target_vertebra = job.vertebra if job.task != "track_frames" else None
        self.allowed_write_vertebrae = (
            set(allowed_vertebrae) if allowed_vertebrae is not None else None
        )
        if self.task == "review":
            self.allowed = set(_REVIEW_TOOLS)
        else:
            self.allowed = set(_READ_ONLY_TOOLS) | set(_WRITE_TOOLS)
        if self.repeat:
            # These tools read primary annotations (or scan primary QC) and
            # must never run in blind/repeat scope.
            self.allowed.discard("track_from_previous")
            self.allowed.discard("get_qc_issues")
        self.drafts: list[dict[str, Any]] = []
        self.missing: list[dict[str, Any]] = []
        self.history_before: dict[Path, bytes | None] = {}
        self.wrote = False
        self.latest_preview: bytes | None = None
        self._render_counter = 0
        self._written_vertebrae: set[str] = set()
        self._candidate_cache: dict[str, dict[str, Any]] = {}
        self.last_write_summary = ""

    def tool_schemas(self) -> list[dict[str, Any]]:
        return [_TOOL_DEFS[name] for name in _TOOL_DEFS if name in self.allowed]

    def _render_path(self, suffix: str = "png") -> Path:
        self._render_counter += 1
        return self.workdir / f"render_{self._render_counter}.{suffix}"

    def _frame_scoped_data_root(self) -> str:
        return self.data_root

    def _capture_before(self, path: Path) -> None:
        if path in self.history_before:
            return
        try:
            self.history_before[path] = path.read_bytes() if path.exists() else None
        except OSError:
            self.history_before[path] = None

    def _write_target_path(self) -> Path:
        session = Session(self.root)
        if self.repeat:
            return session.store.repeat_path(self.image_path, self.repeat)
        return session.store.frame_path(self.image_path)

    def _check_write_scope(self, vertebra: str) -> None:
        if self.task == "review":
            raise ValueError("review task is read-only")
        if vertebra not in VERTEBRAE:
            raise ValueError(f"unknown vertebra: {vertebra}")
        if self.task == "annotate_vertebra" and self.target_vertebra:
            if vertebra != self.target_vertebra:
                raise ValueError(
                    f"this task only allows {self.target_vertebra}; refusing to write {vertebra}"
                )
        if (
            self.allowed_write_vertebrae is not None
            and vertebra not in self.allowed_write_vertebrae
        ):
            raise ValueError(
                f"{vertebra} is not a pending target level for {self.frame_name}"
            )

    def execute(self, name: str, args: dict[str, Any]) -> tuple[Any, list[bytes]]:
        if name not in self.allowed or name not in _DEFAULT_HANDLERS:
            raise ValueError(f"tool not available: {name}")
        if not isinstance(args, dict):
            raise ValueError("tool arguments must be an object")
        handler_name = _DEFAULT_HANDLERS[name]
        return getattr(self, handler_name)(args)

    def _remember_candidates(self, result: Any) -> None:
        if not isinstance(result, dict):
            return
        items = result.get("candidates")
        if not isinstance(items, list):
            return
        for item in items:
            if not isinstance(item, dict):
                continue
            level = str(item.get("vertebra") or "")
            if level not in VERTEBRAE:
                continue
            cached: dict[str, Any] = {"vertebra": level}
            for key in (
                "cx",
                "cy",
                "lam",
                "phi_deg",
                "sign",
                "template_version",
                "template_source",
            ):
                if item.get(key) is not None:
                    cached[key] = item[key]
            if all(key in cached for key in ("cx", "cy", "lam", "phi_deg")):
                self._candidate_cache[level] = cached

    @property
    def write_complete(self) -> bool:
        if self.task == "annotate_vertebra" and self.target_vertebra:
            return self.target_vertebra in self._written_vertebrae
        if self.allowed_write_vertebrae is not None:
            return bool(self.allowed_write_vertebrae) and self.allowed_write_vertebrae.issubset(
                self._written_vertebrae
            )
        return False

    def _upsert_draft(self, entry: dict[str, Any]) -> None:
        self.missing = [
            item
            for item in self.missing
            if not (
                item.get("frame") == entry.get("frame")
                and item.get("vertebra") == entry.get("vertebra")
            )
        ]
        self.drafts = [
            item
            for item in self.drafts
            if not (
                item.get("frame") == entry.get("frame")
                and item.get("vertebra") == entry.get("vertebra")
            )
        ]
        self.drafts.append(entry)

    def _upsert_missing(self, entry: dict[str, Any]) -> None:
        self.drafts = [
            item
            for item in self.drafts
            if not (
                item.get("frame") == entry.get("frame")
                and item.get("vertebra") == entry.get("vertebra")
            )
        ]
        self.missing = [
            item
            for item in self.missing
            if not (
                item.get("frame") == entry.get("frame")
                and item.get("vertebra") == entry.get("vertebra")
            )
        ]
        self.missing.append(entry)

    # -- read / render tools -------------------------------------------------
    def _tool_get_annotation_guide(self, args: dict[str, Any]):
        return mcp_ops.get_annotation_guide(), []

    def _repeat_annotation(self):
        session = Session(self.root)
        return session.store.load_repeat(
            self.image_path, self.repeat, self.width, self.height
        )

    def _tool_get_frame_context(self, args: dict[str, Any]):
        if not self.repeat:
            context = mcp_ops.get_frame_context(
                self.subject_name,
                self.series_name,
                self.frame_name,
                data_root=self._frame_scoped_data_root(),
                include_annotations=True,
            )
            return context, []
        # Repeat scope: only repeat files may be inspected; primary annotations
        # are never read.  Annotation tasks treat the repeat as blind.
        annotation = self._repeat_annotation()
        templates = mcp_ops.list_templates(
            self.subject_name, data_root=self._frame_scoped_data_root()
        )["templates"]
        if self.task == "annotate_vertebra" or self.task == "annotate_frame":
            return {
                "subject": self.subject_name,
                "series": self.series_name,
                "frame": self.frame_name,
                "image_size": [self.width, self.height],
                "frame_status": "hidden",
                "existing_hidden": True,
                "blind_repeat": self.repeat,
                "required_vertebrae": list(VERTEBRAE),
                "unrecorded": list(VERTEBRAE),
                "annotations": {},
                "missing": {},
                "previous_annotated_frames": [],
                "next_annotated_frames": [],
                "templates": templates,
            }, []
        recorded = set(annotation.vertebrae) | set(annotation.missing)
        return {
            "subject": self.subject_name,
            "series": self.series_name,
            "frame": self.frame_name,
            "image_size": [self.width, self.height],
            "frame_status": frame_status(annotation),
            "blind_repeat": self.repeat,
            "required_vertebrae": list(VERTEBRAE),
            "unrecorded": [level for level in VERTEBRAE if level not in recorded],
            "annotations": {
                level: mcp_ops._measurement_summary(measurement)
                for level, measurement in annotation.vertebrae.items()
            },
            "missing": {
                level: record.to_dict()
                for level, record in annotation.missing.items()
            },
            "previous_annotated_frames": [],
            "next_annotated_frames": [],
            "templates": templates,
        }, []

    def _tool_list_templates(self, args: dict[str, Any]):
        vertebra = args.get("vertebra")
        if vertebra is not None and str(vertebra) not in VERTEBRAE:
            raise ValueError(f"unknown vertebra: {vertebra}")
        result = mcp_ops.list_templates(
            self.subject_name,
            str(vertebra) if vertebra else None,
            data_root=self._frame_scoped_data_root(),
        )
        return result, []

    def _tool_get_qc_issues(self, args: dict[str, Any]):
        if self.repeat:
            raise ValueError("get_qc_issues is not available in blind/repeat scope")
        limit = _clamp_int(args.get("limit"), 1, 100, 100)
        return mcp_ops.get_qc_issues(
            self.subject_name,
            data_root=self._frame_scoped_data_root(),
            limit=limit,
        ), []

    def _tool_render_template(self, args: dict[str, Any]):
        vertebra = str(args.get("vertebra") or "")
        if vertebra not in VERTEBRAE:
            raise ValueError(f"unknown vertebra: {vertebra}")
        path = self._render_path()
        meta = mcp_ops.render_template(
            self.subject_name,
            vertebra,
            version=args.get("version"),
            source=args.get("source"),
            data_root=self._frame_scoped_data_root(),
            output_path=str(path),
        )
        return self._image_result(meta, path)

    def _tool_render_frame(self, args: dict[str, Any]):
        path = self._render_path()
        show_existing = bool(args.get("show_existing", True)) and not self.repeat
        candidate_arg = args.get("candidates")
        if candidate_arg is not None and not isinstance(candidate_arg, (list, dict)):
            raise ValueError("candidates must be a list or object")
        meta = mcp_ops.render_frame(
            self.subject_name,
            self.series_name,
            self.frame_name,
            candidates=candidate_arg,
            show_existing=show_existing,
            grid=bool(args.get("grid", True)),
            enhance=bool(args.get("enhance", True)),
            denoise=bool(args.get("denoise", True)),
            temporal_window=args.get("temporal_window"),
            invert=args.get("invert"),
            crop_bbox=args.get("crop_bbox"),
            zoom=args.get("zoom"),
            max_size=_clamp_int(args.get("max_size"), 300, 1200, 1100),
            grid_step=args.get("grid_step"),
            title=str(args.get("title") or ""),
            auto_crop=bool(args.get("auto_crop", False)),
            output_path=str(path),
            data_root=self._frame_scoped_data_root(),
        )
        return self._image_result(meta, path)

    def _tool_render_vertebra(self, args: dict[str, Any]):
        candidate_arg = (
            args.get("candidate") if isinstance(args.get("candidate"), dict) else None
        )
        vertebra = str(args.get("vertebra") or "")
        if not vertebra and candidate_arg is not None:
            vertebra = str(candidate_arg.get("vertebra") or "")
        if vertebra not in VERTEBRAE:
            raise ValueError(
                f"unknown vertebra: {vertebra!r}; pass vertebra (L1..S1) or candidate.vertebra"
            )
        path = self._render_path()
        show_existing = bool(args.get("show_existing", True)) and not self.repeat
        if candidate_arg is None and vertebra in self._candidate_cache:
            candidate_arg = dict(self._candidate_cache[vertebra])
        meta = mcp_ops.render_vertebra(
            self.subject_name,
            self.series_name,
            self.frame_name,
            vertebra,
            candidate=candidate_arg,
            template_version=args.get("template_version"),
            template_source=args.get("template_source"),
            zoom=float(args.get("zoom", 3.0)),
            grid_step=float(args.get("grid_step", 25.0)),
            show_existing=show_existing,
            focus_endplate=bool(args.get("focus_endplate", False)),
            denoise=bool(args.get("denoise", True)),
            temporal_window=args.get("temporal_window"),
            max_size=768,
            output_path=str(path),
            data_root=self._frame_scoped_data_root(),
        )
        return self._image_result(meta, path)

    def _tool_render_grid(self, args: dict[str, Any]):
        path = self._render_path()
        meta = mcp_ops.render_grid(
            self.subject_name,
            self.series_name,
            self.frame_name,
            bbox=args.get("bbox"),
            rows=_clamp_int(args.get("rows"), 1, 12, 4),
            cols=_clamp_int(args.get("cols"), 1, 12, 4),
            max_size=_clamp_int(args.get("max_size"), 300, 1200, 900),
            denoise=bool(args.get("denoise", True)),
            temporal_window=args.get("temporal_window"),
            title=str(args.get("title") or ""),
            output_path=str(path),
            data_root=self._frame_scoped_data_root(),
        )
        return self._image_result(meta, path)

    def _tool_render_landmarks(self, args: dict[str, Any]):
        landmarks = args.get("landmarks")
        if not isinstance(landmarks, list) or not landmarks:
            raise ValueError("landmarks must be a non-empty list")
        path = self._render_path()
        meta = mcp_ops.render_landmarks(
            self.subject_name,
            self.series_name,
            self.frame_name,
            landmarks,
            bbox=args.get("bbox"),
            zoom=args.get("zoom"),
            grid=bool(args.get("grid", True)),
            grid_step=args.get("grid_step"),
            max_size=_clamp_int(args.get("max_size"), 300, 1200, 1000),
            temporal_window=args.get("temporal_window"),
            denoise=bool(args.get("denoise", True)),
            output_path=str(path),
            data_root=self._frame_scoped_data_root(),
        )
        return self._image_result(meta, path)

    def _image_result(self, meta: dict[str, Any], path: Path):
        try:
            data = path.read_bytes()
        except OSError as exc:
            raise ValueError(f"render output missing: {exc}") from exc
        finally:
            try:
                path.unlink()
            except OSError:
                pass
        self.latest_preview = data
        return _compact_meta(meta), [data]

    def _tool_adjust_candidate(self, args: dict[str, Any]):
        candidate = args.get("candidate")
        if not isinstance(candidate, dict):
            raise ValueError("candidate must be an object")
        result = mcp_ops.adjust_candidate(
            candidate,
            dx=float(args.get("dx", 0.0) or 0.0),
            dy=float(args.get("dy", 0.0) or 0.0),
            scale_factor=float(args.get("scale_factor", 1.0) or 1.0),
            rotate_deg=float(args.get("rotate_deg", 0.0) or 0.0),
        )
        return result, []

    def _tool_propose_chain_from_seed(self, args: dict[str, Any]):
        vertebra = str(args.get("vertebra") or "")
        if vertebra not in VERTEBRAE:
            raise ValueError(f"unknown vertebra: {vertebra}")
        result = mcp_ops.propose_chain_from_seed(
            self.subject_name,
            self.series_name,
            self.frame_name,
            vertebra,
            candidate=args.get("candidate") if isinstance(args.get("candidate"), dict) else None,
            cx=args.get("cx"),
            cy=args.get("cy"),
            lam=args.get("lam"),
            phi_deg=args.get("phi_deg"),
            sign=args.get("sign"),
            template_version=args.get("template_version"),
            template_source=args.get("template_source"),
            data_root=self._frame_scoped_data_root(),
        )
        self._remember_candidates(result)
        return result, []

    def _tool_propose_chain_from_seeds(self, args: dict[str, Any]):
        seeds = args.get("seeds")
        if not isinstance(seeds, list) or len(seeds) < 2:
            raise ValueError("seeds must be a list of at least 2 candidates")
        result = mcp_ops.propose_chain_from_seeds(
            self.subject_name,
            self.series_name,
            self.frame_name,
            seeds,
            template_version=args.get("template_version"),
            template_source=args.get("template_source"),
            data_root=self._frame_scoped_data_root(),
        )
        self._remember_candidates(result)
        return result, []

    def _tool_track_from_previous(self, args: dict[str, Any]):
        if self.repeat:
            raise ValueError("track_from_previous is not available in blind/repeat scope")
        vertebrae = args.get("vertebrae")
        if vertebrae is not None:
            if not isinstance(vertebrae, list) or any(
                str(level) not in VERTEBRAE for level in vertebrae
            ):
                raise ValueError("vertebrae must be a list of L1..S1")
            vertebrae = [str(level) for level in vertebrae]
        result = mcp_ops.track_from_previous(
            self.subject_name,
            self.series_name,
            self.frame_name,
            vertebrae=vertebrae,
            data_root=self._frame_scoped_data_root(),
            max_lookback=_clamp_int(args.get("max_lookback"), 1, 60, 30),
        )
        self._remember_candidates(result)
        return result, []

    # -- write tools ---------------------------------------------------------
    def _clean_candidate(self, raw: dict[str, Any]) -> dict[str, Any]:
        if not isinstance(raw, dict):
            raise ValueError("candidate must be an object")
        candidate: dict[str, Any] = {}
        for key in (
            "vertebra",
            "cx",
            "cy",
            "lam",
            "phi_deg",
            "sign",
            "template_version",
            "template_source",
            "bbox",
            "quad",
            "endplate_points",
            "endplate_angle_deg",
        ):
            if key in raw and raw[key] is not None:
                candidate[key] = raw[key]
        vertebra = str(candidate.get("vertebra") or "")
        self._check_write_scope(vertebra)
        # Explicitly never allow the model to smuggle overwrite_confirmed.
        candidate.pop("overwrite_confirmed", None)
        return candidate

    def _manual_draft_conflict(self, annotation, vertebra: str) -> str | None:
        for kind, item in (
            ("measurement", annotation.vertebrae.get(vertebra)),
            ("missing", annotation.missing.get(vertebra)),
        ):
            if item is None or item.review_state != "draft":
                continue
            source = str(item.source or "")
            if not source.lower().startswith("llm"):
                return (
                    f"{vertebra}: existing non-LLM {kind} draft "
                    f"(source={source or 'unknown'})"
                )
        return None

    def _primary_annotation(self):
        session = Session(self.root)
        return session.open_image(
            self.image_path, self.width, self.height
        )

    def _save_candidates_primary(self, candidates: list[dict[str, Any]]) -> dict[str, Any]:
        annotation = self._primary_annotation()
        manual = [
            message
            for message in (
                self._manual_draft_conflict(
                    annotation, str(candidate.get("vertebra") or "")
                )
                for candidate in candidates
            )
            if message
        ]
        if manual:
            raise ValueError(
                "refusing to overwrite manual draft(s): "
                + ", ".join(manual)
                + "; the agent may only replace its own llm drafts"
            )
        return mcp_ops.save_drafts(
            self.subject_name,
            self.series_name,
            self.frame_name,
            candidates,
            source="llm",
            overwrite_confirmed=False,
            data_root=self._frame_scoped_data_root(),
        )

    def _save_candidates_repeat(self, candidates: list[dict[str, Any]]) -> dict[str, Any]:
        assert self.repeat
        session = Session(self.root)
        session.open_repeat(
            self.image_path, self.repeat, self.width, self.height
        )
        annotation = session.frame
        seen: set[str] = set()
        for index, candidate in enumerate(candidates):
            vertebra = str(candidate.get("vertebra") or "")
            if vertebra not in VERTEBRAE:
                raise ValueError(f"candidate {index} has invalid vertebra: {vertebra!r}")
            if vertebra in seen:
                raise ValueError(f"duplicate candidate for vertebra {vertebra}")
            seen.add(vertebra)
        conflicts = [
            message
            for message in (mcp_ops._conflict_for(annotation, level) for level in seen)
            if message
        ]
        if conflicts:
            raise ValueError(
                "refusing to overwrite confirmed annotation(s): "
                + ", ".join(conflicts)
                + "; confirmed records are never overwritten by the agent"
            )
        manual = [
            message
            for message in (
                self._manual_draft_conflict(annotation, level) for level in seen
            )
            if message
        ]
        if manual:
            raise ValueError(
                "refusing to overwrite manual draft(s): "
                + ", ".join(manual)
                + "; the agent may only replace its own llm drafts"
            )
        prepared = []
        for index, candidate in enumerate(candidates):
            vertebra = str(candidate["vertebra"])
            template = mcp_ops._pick_template(
                session,
                vertebra,
                candidate.get("template_version"),
                candidate.get("template_source"),
            )
            resolved = mcp_ops._resolve_candidate(
                candidate, template, context=f"candidate {index} ({vertebra})"
            )
            prepared.append((vertebra, template, resolved))
        gray = load_gray(self.image_path)
        measurements = []
        for index, (vertebra, template, resolved) in enumerate(prepared):
            measurement = mcp_ops._draft_measurement(
                session,
                vertebra,
                resolved["cx"],
                resolved["cy"],
                resolved["lam"],
                resolved["phi_deg"],
                sign=resolved["sign"],
                template_version=resolved["template_version"],
                template_source=resolved["template_source"],
                source="llm",
                gray=gray,
                context=f"candidate {index} ({vertebra})",
                template=template,
            )
            measurements.append((vertebra, measurement, resolved, template))
        snapshot = annotation.to_dict()
        try:
            for vertebra, measurement, _resolved, _template in measurements:
                annotation.missing.pop(vertebra, None)
                annotation.vertebrae[vertebra] = measurement
            session.save_frame()
        except OSError:
            from .models import FrameAnnotation
            session.frame = FrameAnnotation.from_dict(snapshot)
            raise
        status = frame_status(session.frame)
        results = []
        for vertebra, measurement, resolved, _template in measurements:
            row = mcp_ops._draft_result(
                self.root, self.entry, self.image_path, vertebra, measurement, status
            )
            row.update(
                {
                    "bbox": resolved["bbox"],
                    "endplate_angle_deg": resolved["endplate_angle_deg"],
                    "input_mode": resolved["input_mode"],
                    "lam_clamped": bool(resolved["lam_clamped"]),
                }
            )
            results.append(row)
        return {
            "ok": True,
            "subject": self.root.name,
            "series": self.entry.name,
            "frame": self.image_path.name,
            "saved": len(results),
            "frame_status": status,
            "results": results,
        }

    def _save_candidates(self, raw_candidates: list[dict[str, Any]]) -> dict[str, Any]:
        if not raw_candidates:
            raise ValueError("candidates must not be empty")
        if len(raw_candidates) > 6:
            raise ValueError("at most 6 candidates per call")
        candidates = [self._clean_candidate(raw) for raw in raw_candidates]
        for candidate in candidates:
            vertebra = str(candidate["vertebra"])
            if vertebra in self._written_vertebrae:
                raise ValueError(
                    f"{vertebra} was already saved or marked missing in this run; "
                    "do not write the same vertebra twice"
                )
        if self.repeat:
            session = Session(self.root)
            annotation = session.open_repeat(
                self.image_path, self.repeat, self.width, self.height
            )
        else:
            annotation = self._primary_annotation()
        kept: list[dict[str, Any]] = []
        skipped: list[dict[str, Any]] = []
        manual_messages: list[str] = []
        for candidate in candidates:
            level = str(candidate["vertebra"])
            message = self._manual_draft_conflict(annotation, level)
            if message:
                manual_messages.append(message)
                skipped.append({"vertebra": level, "reason": message})
            else:
                kept.append(candidate)
        if not kept:
            raise ValueError(
                "refusing to overwrite manual draft(s): "
                + ", ".join(manual_messages)
                + "; the agent may only replace its own llm drafts"
            )
        if manual_messages:
            self.job.add_warning(
                "人工草稿未覆盖：" + "; ".join(manual_messages)
            )
        if self.repeat:
            result = self._save_candidates_repeat(kept)
        else:
            result = self._save_candidates_primary(kept)
        if skipped:
            result["skipped"] = skipped
        saved_levels: list[str] = []
        for row in result.get("results", []):
            level = str(row.get("vertebra"))
            entry = {
                "vertebra": level,
                "frame": row.get("frame") or self.frame_name,
                "series": row.get("series") or self.series_name,
                "angle_deg": row.get("angle_deg"),
                "lam": row.get("lam"),
                "cx": row.get("cx"),
                "cy": row.get("cy"),
                "review_state": row.get("review_state", "draft"),
                "source": row.get("source", "llm"),
                "template_version": row.get("template_version"),
                "template_source": row.get("template_source"),
                "edge_score": row.get("edge_score"),
                "input_mode": row.get("input_mode"),
            }
            self._upsert_draft(entry)
            self._written_vertebrae.add(level)
            saved_levels.append(level)
        self.last_write_summary = f"已保存 {'、'.join(saved_levels)} 草稿"
        self.wrote = True
        return result

    def _tool_save_draft(self, args: dict[str, Any]):
        result = self._save_candidates([args])
        saved = result["results"][0]
        return {
            "ok": True,
            "saved": True,
            "result": saved,
            "frame_status": result.get("frame_status"),
        }, []

    def _tool_save_drafts(self, args: dict[str, Any]):
        raw = args.get("candidates")
        if not isinstance(raw, list):
            raise ValueError("candidates must be a list")
        result = self._save_candidates([item for item in raw if isinstance(item, dict)])
        payload = {
            "ok": True,
            "saved": result.get("saved", 0),
            "results": result.get("results", []),
            "frame_status": result.get("frame_status"),
        }
        if result.get("skipped"):
            payload["skipped"] = result["skipped"]
        return payload, []

    def _tool_mark_missing(self, args: dict[str, Any]):
        vertebra = str(args.get("vertebra") or "")
        self._check_write_scope(vertebra)
        if vertebra in self._written_vertebrae:
            raise ValueError(
                f"{vertebra} was already saved or marked missing in this run; "
                "do not write the same vertebra twice"
            )
        reason = str(args.get("reason") or "occluded")
        note = str(args.get("note") or "")[:240]
        if reason not in {
            "out_of_view",
            "occluded",
            "blurred",
            "endplate_not_visible",
            "template_fail",
            "other",
        }:
            raise ValueError(f"unknown missing reason: {reason}")
        if self.repeat:
            session = Session(self.root)
            session.open_repeat(
                self.image_path, self.repeat, self.width, self.height
            )
            annotation = session.frame
            conflict = mcp_ops._conflict_for(annotation, vertebra)
            if conflict:
                raise ValueError(
                    f"refusing to overwrite confirmed annotation: {conflict}; "
                    "confirmed records are never overwritten by the agent"
                )
            manual = self._manual_draft_conflict(annotation, vertebra)
            if manual:
                raise ValueError(
                    f"refusing to overwrite manual draft: {manual}; "
                    "the agent may only replace its own llm drafts"
                )
            record = MissingRecord(
                vertebra=vertebra,
                reason=reason,
                position="missing",
                direction="missing",
                note=note,
                review_state="draft",
                source="llm",
            )
            session.mark_missing(record)
            result = {
                "ok": True,
                "subject": self.root.name,
                "series": self.entry.name,
                "frame": self.image_path.name,
                "vertebra": vertebra,
                "reason": reason,
                "note": note,
                "review_state": record.review_state,
                "source": record.source,
                "frame_status": frame_status(session.frame),
            }
        else:
            annotation = self._primary_annotation()
            manual = self._manual_draft_conflict(annotation, vertebra)
            if manual:
                raise ValueError(
                    f"refusing to overwrite manual draft: {manual}; "
                    "the agent may only replace its own llm drafts"
                )
            result = mcp_ops.mark_missing(
                self.subject_name,
                self.series_name,
                self.frame_name,
                vertebra,
                reason=reason,
                note=note,
                overwrite_confirmed=False,
                source="llm",
                data_root=self._frame_scoped_data_root(),
            )
        self._upsert_missing(
            {
                "vertebra": result.get("vertebra", vertebra),
                "frame": self.frame_name,
                "reason": result.get("reason", reason),
                "note": result.get("note", note),
                "review_state": result.get("review_state", "draft"),
                "source": result.get("source", "llm"),
            }
        )
        self._written_vertebrae.add(vertebra)
        self.last_write_summary = f"已标记 {vertebra} 缺失"
        self.wrote = True
        return result, []


_DEFAULT_HANDLERS: dict[str, str] = {
    "get_annotation_guide": "_tool_get_annotation_guide",
    "get_frame_context": "_tool_get_frame_context",
    "list_templates": "_tool_list_templates",
    "get_qc_issues": "_tool_get_qc_issues",
    "render_template": "_tool_render_template",
    "render_frame": "_tool_render_frame",
    "render_vertebra": "_tool_render_vertebra",
    "render_grid": "_tool_render_grid",
    "render_landmarks": "_tool_render_landmarks",
    "adjust_candidate": "_tool_adjust_candidate",
    "propose_chain_from_seed": "_tool_propose_chain_from_seed",
    "propose_chain_from_seeds": "_tool_propose_chain_from_seeds",
    "track_from_previous": "_tool_track_from_previous",
    "save_draft": "_tool_save_draft",
    "save_drafts": "_tool_save_drafts",
    "mark_missing": "_tool_mark_missing",
}
