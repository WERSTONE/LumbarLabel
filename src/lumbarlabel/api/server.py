"""Local HTTP API for the LumbarLabel Tauri/React frontend.

Run:
    python -m lumbarlabel.api --host 127.0.0.1 --port 8765 --data-root <dir> \
        [--static frontend/dist]

The server binds loopback only, uses only the Python standard library for
HTTP handling, and delegates all annotation storage/geometry work to the
existing core modules (``Session``, ``SubjectStore``, ``geometry``,
``imaging``, ``guidance`` and ``mcp_ops``).  Every request uses a short-lived
``Session`` so external MCP writes are visible immediately on the next read.

Payload builders are split by domain into the neighboring ``handlers_*``
modules; their symbols are re-exported here for backwards compatibility.
"""
from __future__ import annotations

import argparse
import hmac
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
import json
import logging
import os
from pathlib import Path
import re
import traceback
from typing import Any
from urllib.parse import parse_qs, unquote, urlsplit

from .common import (
    ApiError,
    _IMAGE_CONTENT_TYPES,
    _STATIC_CONTENT_TYPES,
    _body_alias_str,
    _body_anchor,
    _body_bool,
    _body_optional_int,
    _body_optional_str,
    _body_required_int,
    _body_required_str,
    _content_disposition,
    _content_type_for_image,
    _content_type_for_static,
    _file_signature,
    _json_default,
    _parse_arc_indices,
    _parse_contour,
    _parse_repeat,
    _query_bool,
    _query_int,
    _query_value,
    _require_vertebra,
)
from .frame_store import (
    _frame_detail,
    _load_frame_session,
    _repeat_payload_fields,
    _save_frame_transactionally,
    _template_summary_payload,
    _templates_payload,
)
from .handlers_agent import (
    _agent_config_payload,
    _agent_config_update_payload,
    _agent_job_cancel_payload,
    _agent_job_create_payload,
    _agent_job_get_payload,
    _agent_job_retry_payload,
    _agent_jobs_list_payload,
    _agent_test_capabilities_payload,
    _agent_test_payload,
    _agent_track_preflight_payload,
)
from .handlers_analytics import _analytics_curves_payload
from .handlers_backup import (
    _backup_create_payload,
    _backup_restore_payload,
    _backup_status_payload,
)
from .handlers_branches import (
    _branch_rows,
    _branches_payload,
    _delete_branch_payload,
    _resolve_branch_stem,
    _save_branch_payload,
    _validate_branch_fields,
)
from .handlers_mcp_config import _mcp_config_payload
from .handlers_measurements import (
    _MISSING_POSITIONS,
    _clear_missing_payload,
    _confirm_payload,
    _delete_payload,
    _guidance_payload,
    _mark_missing_payload,
    _resolve_payload,
    _save_measurement_payload,
    _select_template_payload,
)
from .handlers_qc_settings import (
    _qc_ignore_clear_payload,
    _qc_ignore_payload,
    _qc_settings_get_payload,
    _qc_settings_update_payload,
)
from .handlers_review import (
    _export_history_payload,
    _export_response,
    _export_summary_payload,
    _qc_payload,
    _qc_report_response,
    _repeat_aggregate_payload,
    _repeat_compare_payload,
    _repeats_payload,
    _review_queue_payload,
)
from .handlers_template_library import (
    _template_library_delete_payload,
    _template_library_get_payload,
    _template_library_import_payload,
    _template_library_save_payload,
)
from .handlers_templates_batch import (
    _batch_apply_payload,
    _batch_preview_payload,
    _carry_payload,
    _delete_template_payload,
    _import_templates_payload,
    _save_template_payload,
    _templates_get_payload,
)
from .handlers_workspace import (
    _context_payload,
    _data_root_payload,
    _data_root_scan_payload,
    _frames_payload,
    _health_payload,
    _image_response,
    _series_payload,
    _subjects_payload,
    _template_atlas_response,
)
from .history import (
    HISTORY_LIMIT,
    _FileSnapshot,
    _HistoryEntry,
    _HistoryState,
    _capture_history_files,
    _delete_repeat_payload,
    _frame_history_paths,
    _history_get_payload,
    _history_jump_payload,
    _history_log_payload,
    _history_state_payload,
    _history_step_payload,
    _history_summary,
    _record_history,
    _repeat_history_paths,
    _restore_history_files,
    _snapshots_match,
)
from .state import ApiState, IMAGE_CACHE_SIZE

logger = logging.getLogger("lumbarlabel.api")

MAX_BODY_BYTES = 16 * 1024 * 1024

_TOKEN_QUERY_RE = re.compile(r"(?i)([?&]token=)[^&\s]*")
_ALLOWED_EXACT_ORIGINS = {
    "http://tauri.localhost",
    "https://tauri.localhost",
    "tauri://localhost",
}
_LOOPBACK_ORIGIN_RE = re.compile(
    r"^http://(127\.0\.0\.1|localhost)(?::(\d{1,5}))?$", re.IGNORECASE
)


def _configured_api_token() -> str | None:
    raw = os.environ.get("LUMBARLABEL_API_TOKEN")
    if raw is None or raw == "":
        return None
    return raw


def _is_allowed_origin(origin: str) -> bool:
    value = str(origin).strip()
    if not value:
        return False
    if value.lower() in _ALLOWED_EXACT_ORIGINS:
        return True
    match = _LOOPBACK_ORIGIN_RE.match(value)
    if match is None:
        return False
    port = match.group(2)
    if port is not None:
        try:
            port_number = int(port)
        except ValueError:
            return False
        if port_number < 1 or port_number > 65535:
            return False
    return True



# ---------------------------------------------------------------------------
# HTTP server
# ---------------------------------------------------------------------------
class ApiRequestHandler(BaseHTTPRequestHandler):
    protocol_version = "HTTP/1.1"
    server_version = "LumbarLabelAPI/1.0"

    @property
    def api_state(self) -> ApiState:
        return self.server.api_state  # type: ignore[attr-defined]

    def log_message(self, format: str, *args: Any) -> None:
        text = format % args
        text = _TOKEN_QUERY_RE.sub(r"\1<redacted>", text)
        logger.debug("%s - %s", self.address_string(), text)

    # -- auth / CORS helpers ------------------------------------------------
    def _authorize_api_request(
        self, method: str, path: str, parsed: Any
    ) -> None:
        expected = _configured_api_token()
        if expected is None:
            return
        if method == "GET" and path == "/api/health":
            return
        if not (path == "/api" or path.startswith("/api/")):
            return
        candidates: list[str] = []
        header = self.headers.get("X-LumbarLabel-Token")
        if header is not None:
            candidates.append(header)
        query = parse_qs(parsed.query, keep_blank_values=True)
        candidates.extend(query.get("token", []))
        expected_bytes = expected.encode("utf-8")
        for candidate in candidates:
            if hmac.compare_digest(candidate.encode("utf-8"), expected_bytes):
                return
        raise ApiError(
            401,
            "unauthorized",
            "missing or invalid API token (X-LumbarLabel-Token or token query parameter)",
        )

    def _send_cors_headers(self) -> None:
        self.send_header("Vary", "Origin")
        origin = self.headers.get("Origin")
        if not origin or not _is_allowed_origin(origin):
            return
        self.send_header("Access-Control-Allow-Origin", origin)
        self.send_header(
            "Access-Control-Allow-Methods", "GET, POST, OPTIONS"
        )
        self.send_header(
            "Access-Control-Allow-Headers",
            "Content-Type, X-LumbarLabel-Token",
        )
        self.send_header("Access-Control-Max-Age", "86400")

    def _authorize_mutation_request(self) -> None:
        """Reject cross-origin or non-JSON POSTs (blocks simple CSRF writes)."""
        origin = self.headers.get("Origin")
        if origin and not _is_allowed_origin(origin):
            raise ApiError(
                403,
                "cross-origin request rejected",
                f"origin not allowed: {origin}",
            )
        content_type = (self.headers.get("Content-Type") or "").split(";", 1)[0].strip().lower()
        if content_type != "application/json":
            raise ApiError(
                415,
                "Content-Type must be application/json",
                f"got {content_type or 'missing'}",
            )

    def _send_bytes(
        self,
        status: int,
        body: bytes,
        content_type: str,
        extra_headers: dict[str, str] | None = None,
    ) -> None:
        self.send_response(int(status))
        self._send_cors_headers()
        self.send_header("Content-Type", content_type)
        self.send_header("Content-Length", str(len(body)))
        if extra_headers:
            for key, value in extra_headers.items():
                self.send_header(key, value)
        self.end_headers()
        if self.command != "HEAD" and body:
            self.wfile.write(body)

    def _send_json(self, status: int, payload: Any) -> None:
        body = json.dumps(
            payload,
            ensure_ascii=False,
            allow_nan=False,
            default=_json_default,
        ).encode("utf-8")
        self._send_bytes(
            status,
            body,
            "application/json; charset=utf-8",
            {"Cache-Control": "no-store"},
        )

    def _send_error_payload(self, status: int, exc: BaseException) -> None:
        if isinstance(exc, ApiError):
            payload = {"error": exc.message, "detail": exc.detail}
        elif isinstance(exc, FileNotFoundError):
            payload = {
                "error": str(exc) or "not found",
                "detail": "resource not found",
            }
        elif isinstance(exc, PermissionError):
            payload = {
                "error": str(exc) or "permission denied",
                "detail": "access denied",
            }
        elif isinstance(exc, ValueError):
            payload = {
                "error": str(exc) or "invalid request",
                "detail": "invalid request",
            }
        elif isinstance(exc, OSError):
            text = str(exc) or "I/O error"
            if "外部修改" in text or "external" in text.lower():
                payload = {
                    "error": text,
                    "detail": "annotation file changed externally; reload the frame and retry",
                }
            else:
                payload = {"error": text, "detail": "internal I/O error"}
        else:
            message = str(exc) or type(exc).__name__
            payload = {
                "error": "internal server error",
                "detail": f"{type(exc).__name__}: {message}",
            }
        try:
            self._send_json(status, payload)
        except (BrokenPipeError, ConnectionResetError, OSError):
            pass

    def _handle_exception(self, exc: BaseException) -> None:
        if isinstance(exc, (BrokenPipeError, ConnectionResetError)):
            return
        if isinstance(exc, ApiError):
            status = exc.status
        elif isinstance(exc, FileNotFoundError):
            status = 404
        elif isinstance(exc, PermissionError):
            status = 403
        elif isinstance(exc, ValueError):
            status = 400
        elif isinstance(exc, OSError):
            text = str(exc)
            status = (
                409
                if ("外部修改" in text or "external" in text.lower())
                else 500
            )
        else:
            status = 500
        if status >= 500:
            logger.error("API request failed: %s", exc)
            logger.debug("%s", traceback.format_exc())
        self._send_error_payload(status, exc)

    def _read_json_body(self) -> dict[str, Any]:
        raw_length = self.headers.get("Content-Length")
        if raw_length is None:
            raise ApiError(
                400,
                "request body is required",
                "Content-Length header is missing",
            )
        try:
            length = int(raw_length)
        except (TypeError, ValueError) as exc:
            raise ApiError(
                400, "invalid Content-Length header", f"got {raw_length!r}"
            ) from exc
        if length < 0:
            raise ApiError(
                400, "invalid Content-Length header", f"got {length}"
            )
        if length > MAX_BODY_BYTES:
            raise ApiError(
                413,
                "request body too large",
                f"maximum {MAX_BODY_BYTES} bytes",
            )
        raw = self.rfile.read(length) if length else b""
        if not raw:
            raise ApiError(
                400, "request body must be a JSON object", "empty request body"
            )
        try:
            text = raw.decode("utf-8")
        except UnicodeDecodeError as exc:
            raise ApiError(
                400, "request body must be UTF-8", str(exc)
            ) from exc
        try:
            data = json.loads(text)
        except json.JSONDecodeError as exc:
            raise ApiError(400, "invalid JSON request body", str(exc)) from exc
        if not isinstance(data, dict):
            raise ApiError(
                400,
                "request body must be a JSON object",
                f"got {type(data).__name__}",
            )
        return data

    # -- HTTP verbs ---------------------------------------------------------
    def do_OPTIONS(self) -> None:  # noqa: N802
        self.send_response(204)
        self._send_cors_headers()
        self.send_header("Content-Length", "0")
        self.end_headers()

    def do_GET(self) -> None:  # noqa: N802
        try:
            parsed = urlsplit(self.path)
            path = parsed.path or "/"
            if path != "/":
                path = path.rstrip("/") or "/"
            if path == "/api" or path.startswith("/api/"):
                if path == "/api":
                    self._authorize_api_request("GET", path, parsed)
                    raise ApiError(404, "not found", f"unknown API endpoint: {path}")
                self._authorize_api_request("GET", path, parsed)
                query = parse_qs(parsed.query, keep_blank_values=True)
                self._handle_api_get(path, query)
            else:
                self._serve_static(parsed.path or "/")
        except (BrokenPipeError, ConnectionResetError):
            pass
        except BaseException as exc:  # noqa: BLE001 - converted to JSON errors
            self._handle_exception(exc)

    def do_POST(self) -> None:  # noqa: N802
        try:
            parsed = urlsplit(self.path)
            path = parsed.path or "/"
            if path != "/":
                path = path.rstrip("/") or "/"
            if not (path == "/api" or path.startswith("/api/")):
                raise ApiError(
                    404, "not found", f"unknown endpoint: {path}"
                )
            if path == "/api":
                self._authorize_api_request("POST", path, parsed)
                raise ApiError(404, "not found", f"unknown API endpoint: {path}")
            self._authorize_api_request("POST", path, parsed)
            self._authorize_mutation_request()
            body = self._read_json_body()
            self._handle_api_post(path, body)
        except (BrokenPipeError, ConnectionResetError):
            pass
        except BaseException as exc:  # noqa: BLE001 - converted to JSON errors
            self._handle_exception(exc)

    # -- API routes ---------------------------------------------------------
    def _handle_api_get(
        self, path: str, query: dict[str, list[str]]
    ) -> None:
        state = self.api_state
        if path == "/api/health":
            self._send_json(200, _health_payload(state))
            return
        if path == "/api/settings/scan":
            self._send_json(200, _data_root_scan_payload(state, query))
            return
        if path == "/api/backup":
            self._send_json(200, _backup_status_payload(state, query))
            return
        if path == "/api/mcp/config":
            self._send_json(200, _mcp_config_payload(state, query))
            return
        if path == "/api/analytics/curves":
            self._send_json(200, _analytics_curves_payload(state, query))
            return
        if path == "/api/qc/settings":
            self._send_json(200, _qc_settings_get_payload(state, query))
            return
        if path == "/api/template-library":
            self._send_json(200, _template_library_get_payload(state, query))
            return
        if path == "/api/subjects":
            self._send_json(200, _subjects_payload(state))
            return
        if path == "/api/series":
            self._send_json(200, _series_payload(state, query))
            return
        if path == "/api/frames":
            self._send_json(200, _frames_payload(state, query))
            return
        if path == "/api/context":
            self._send_json(200, _context_payload(state, query))
            return
        if path == "/api/image":
            data, content_type = _image_response(state, query)
            self._send_bytes(
                200,
                data,
                content_type,
                {"Cache-Control": "no-cache"},
            )
            return
        if path == "/api/template_atlas":
            data, content_type = _template_atlas_response(state, query)
            self._send_bytes(
                200, data, content_type, {"Cache-Control": "no-store"}
            )
            return
        if path == "/api/templates":
            self._send_json(200, _templates_get_payload(state, query))
            return
        if path == "/api/branches":
            self._send_json(200, _branches_payload(state, query))
            return
        if path == "/api/qc":
            self._send_json(200, _qc_payload(state, query))
            return
        if path == "/api/review/queue":
            self._send_json(200, _review_queue_payload(state, query))
            return
        if path == "/api/export/summary":
            self._send_json(200, _export_summary_payload(state, query))
            return
        if path == "/api/export/history":
            self._send_json(200, _export_history_payload(state, query))
            return
        if path == "/api/export/qc-report":
            data, filename = _qc_report_response(state, query)
            self._send_bytes(
                200,
                data,
                "text/html; charset=utf-8",
                {
                    "Content-Disposition": _content_disposition(filename),
                    "Cache-Control": "no-store",
                },
            )
            return
        if path == "/api/export":
            data, filename = _export_response(state, query)
            self._send_bytes(
                200,
                data,
                "application/zip",
                {
                    "Content-Disposition": _content_disposition(filename),
                    "Cache-Control": "no-store",
                },
            )
            return
        if path == "/api/repeats":
            self._send_json(200, _repeats_payload(state, query))
            return
        if path == "/api/repeats/compare":
            self._send_json(200, _repeat_compare_payload(state, query))
            return
        if path == "/api/repeats/aggregate":
            self._send_json(200, _repeat_aggregate_payload(state, query))
            return
        if path == "/api/history":
            self._send_json(200, _history_get_payload(state, query))
            return
        if path == "/api/history/log":
            self._send_json(200, _history_log_payload(state, query))
            return
        if path == "/api/agent/config":
            self._send_json(200, _agent_config_payload(state))
            return
        if path == "/api/agent/track_preflight":
            self._send_json(200, _agent_track_preflight_payload(state, query))
            return
        if path == "/api/agent/jobs":
            self._send_json(200, _agent_jobs_list_payload(state, query))
            return
        preview_match = re.fullmatch(r"/api/agent/jobs/([^/]+)/preview", path)
        if preview_match:
            job_id = unquote(preview_match.group(1))
            data = state.agent_manager.get_preview(job_id)
            if data is None:
                raise ApiError(
                    404,
                    "agent preview not available",
                    f"job id: {job_id}",
                )
            self._send_bytes(
                200,
                data,
                "image/png",
                {"Cache-Control": "no-store"},
            )
            return
        job_match = re.fullmatch(r"/api/agent/jobs/([^/]+)", path)
        if job_match:
            job_id = unquote(job_match.group(1))
            self._send_json(
                200, _agent_job_get_payload(state, job_id, query)
            )
            return
        raise ApiError(404, "not found", f"unknown API endpoint: {path}")

    def _handle_api_post(self, path: str, body: dict[str, Any]) -> None:
        state = self.api_state
        if path == "/api/settings/data_root":
            self._send_json(200, _data_root_payload(state, body))
            return
        if path == "/api/backup/create":
            self._send_json(200, _backup_create_payload(state, body))
            return
        if path == "/api/backup/restore":
            self._send_json(200, _backup_restore_payload(state, body))
            return
        if path == "/api/qc/settings":
            self._send_json(200, _qc_settings_update_payload(state, body))
            return
        if path == "/api/qc/ignore":
            self._send_json(200, _qc_ignore_payload(state, body))
            return
        if path == "/api/qc/ignore/clear":
            self._send_json(200, _qc_ignore_clear_payload(state, body))
            return
        if path == "/api/history/jump":
            self._send_json(200, _history_jump_payload(state, body))
            return
        if path == "/api/template-library/save":
            self._send_json(200, _template_library_save_payload(state, body))
            return
        if path == "/api/template-library/import":
            self._send_json(200, _template_library_import_payload(state, body))
            return
        if path == "/api/template-library/delete":
            self._send_json(200, _template_library_delete_payload(state, body))
            return
        if path == "/api/resolve":
            self._send_json(200, _resolve_payload(state, body))
            return
        if path == "/api/guidance/suggest":
            self._send_json(200, _guidance_payload(state, body))
            return
        if path == "/api/measurements/save":
            self._send_json(200, _save_measurement_payload(state, body))
            return
        if path == "/api/measurements/confirm":
            self._send_json(200, _confirm_payload(state, body))
            return
        if path == "/api/measurements/delete":
            self._send_json(200, _delete_payload(state, body))
            return
        if path == "/api/measurements/batch_apply":
            self._send_json(200, _batch_apply_payload(state, body))
            return
        if path == "/api/measurements/batch_preview":
            self._send_json(200, _batch_preview_payload(state, body))
            return
        if path == "/api/measurements/carry":
            self._send_json(200, _carry_payload(state, body))
            return
        if path == "/api/missing":
            self._send_json(200, _mark_missing_payload(state, body))
            return
        if path == "/api/missing/clear":
            self._send_json(200, _clear_missing_payload(state, body))
            return
        if path == "/api/templates":
            self._send_json(200, _save_template_payload(state, body))
            return
        if path == "/api/templates/import":
            self._send_json(200, _import_templates_payload(state, body))
            return
        if path == "/api/templates/delete":
            self._send_json(200, _delete_template_payload(state, body))
            return
        if path == "/api/templates/select":
            with state.mutation_lock:
                self._send_json(200, _select_template_payload(state, body))
            return
        if path == "/api/branches":
            self._send_json(200, _save_branch_payload(state, body))
            return
        if path == "/api/branches/delete":
            self._send_json(200, _delete_branch_payload(state, body))
            return
        if path == "/api/repeats/delete":
            self._send_json(200, _delete_repeat_payload(state, body))
            return
        if path == "/api/history/undo":
            self._send_json(200, _history_step_payload(state, body, "undo"))
            return
        if path == "/api/history/redo":
            self._send_json(200, _history_step_payload(state, body, "redo"))
            return
        if path == "/api/agent/config":
            self._send_json(200, _agent_config_update_payload(state, body))
            return
        if path == "/api/agent/test":
            self._send_json(200, _agent_test_payload(state, body))
            return
        if path == "/api/agent/test_capabilities":
            self._send_json(200, _agent_test_capabilities_payload(state, body))
            return
        if path == "/api/agent/jobs":
            self._send_json(200, _agent_job_create_payload(state, body))
            return
        cancel_match = re.fullmatch(r"/api/agent/jobs/([^/]+)/cancel", path)
        if cancel_match:
            job_id = unquote(cancel_match.group(1))
            self._send_json(200, _agent_job_cancel_payload(state, job_id))
            return
        retry_match = re.fullmatch(r"/api/agent/jobs/([^/]+)/retry", path)
        if retry_match:
            job_id = unquote(retry_match.group(1))
            self._send_json(200, _agent_job_retry_payload(state, job_id))
            return
        raise ApiError(404, "not found", f"unknown API endpoint: {path}")

    # -- static frontend ----------------------------------------------------
    def _serve_static(self, raw_path: str) -> None:
        state = self.api_state
        if state.static_dir is None:
            raise ApiError(
                404,
                "not found",
                "static frontend is not configured (start with --static)",
            )
        try:
            decoded = unquote(raw_path, encoding="utf-8", errors="strict")
        except UnicodeDecodeError as exc:
            raise ApiError(400, "invalid URL encoding", str(exc)) from exc
        if "\x00" in decoded:
            raise ApiError(400, "invalid URL path", "null byte in path")
        static_root = state.static_dir.resolve()
        relative = decoded.lstrip("/")
        if relative == "":
            target = (static_root / "index.html").resolve()
        else:
            candidate = (static_root / relative).resolve()
            try:
                candidate.relative_to(static_root)
            except ValueError as exc:
                raise ApiError(
                    403,
                    "forbidden static path",
                    f"path escapes static root: {decoded!r}",
                ) from exc
            if candidate.is_dir():
                target = (candidate / "index.html").resolve()
                try:
                    target.relative_to(static_root)
                except ValueError as exc:
                    raise ApiError(
                        403, "forbidden static path", "index escapes static root"
                    ) from exc
            else:
                target = candidate
        if target.is_file():
            self._send_static_file(target)
            return
        # SPA fallback for client-side routes (never for /api).
        index = (static_root / "index.html").resolve()
        if index.is_file():
            self._send_static_file(index)
            return
        raise ApiError(404, "not found", f"static file not found: {decoded!r}")

    def _send_static_file(self, path: Path) -> None:
        data = path.read_bytes()
        self._send_bytes(
            200,
            data,
            _content_type_for_static(path),
            {"Cache-Control": "no-cache"},
        )


class ApiHTTPServer(ThreadingHTTPServer):
    daemon_threads = True
    # On Windows SO_REUSEADDR lets a second server bind the same live port,
    # which would silently split requests between instances.
    allow_reuse_address = os.name != "nt"

    def __init__(self, server_address, RequestHandlerClass, state: ApiState):
        self.api_state = state
        super().__init__(server_address, RequestHandlerClass)

    def server_close(self) -> None:
        try:
            self.api_state.agent_manager.shutdown()
        finally:
            super().server_close()


def create_server(
    state: ApiState,
    host: str = "127.0.0.1",
    port: int = 8765,
) -> ApiHTTPServer:
    if host not in {"127.0.0.1", "localhost"}:
        raise ValueError(
            "the LumbarLabel API only binds loopback addresses (127.0.0.1)"
        )
    return ApiHTTPServer((host, int(port)), ApiRequestHandler, state)


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(
        prog="python -m lumbarlabel.api",
        description="Run the local LumbarLabel HTTP API sidecar (loopback only).",
    )
    parser.add_argument(
        "--host",
        default="127.0.0.1",
        help="loopback host to bind (default: 127.0.0.1)",
    )
    parser.add_argument(
        "--port",
        type=int,
        default=8765,
        help="port to listen on, 0 for an ephemeral port (default: 8765)",
    )
    parser.add_argument(
        "--data-root",
        default=None,
        help="subject data root (default: LUMBARLABEL_DATA_ROOT or project default)",
    )
    parser.add_argument(
        "--static",
        default=None,
        help="optional static frontend directory (e.g. frontend/dist)",
    )
    parser.add_argument(
        "--log-level",
        default="INFO",
        help="logging level (default: INFO)",
    )
    args = parser.parse_args(argv)
    if args.host not in {"127.0.0.1", "localhost"}:
        parser.error(
            "the API sidecar only binds loopback addresses (--host 127.0.0.1)"
        )
    if args.port < 0 or args.port > 65535:
        parser.error("--port must be between 0 and 65535")
    logging.basicConfig(
        level=getattr(logging, str(args.log_level).upper(), logging.INFO),
        format="%(asctime)s %(levelname)s %(name)s: %(message)s",
    )
    state = ApiState(data_root=args.data_root, static_dir=args.static)
    server = create_server(state, host=args.host, port=args.port)
    host, port = server.server_address[:2]
    print(
        f"LumbarLabel API listening on http://{host}:{port} "
        f"(data_root={state.data_root})",
        flush=True,
    )
    try:
        server.serve_forever()
    except KeyboardInterrupt:
        pass
    finally:
        server.server_close()
    return 0
