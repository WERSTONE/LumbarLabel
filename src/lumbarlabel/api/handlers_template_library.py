"""Local shared template library endpoints (save/list/import/delete)."""
from __future__ import annotations

from typing import Any

from ..core import mcp_ops
from ..core.models import Template
from ..core.session import Session
from ..core.template_library import (
    TemplateLibraryConflictError,
    delete_entry,
    get_entry,
    list_entries,
    save_entry,
)
from .common import (
    ApiError,
    _body_bool,
    _body_required_str,
)
from .frame_store import _templates_payload
from .handlers_templates_batch import (
    _import_variants_into_target,
    _parse_template_levels,
)


def _template_library_get_payload(
    state: Any, query: dict[str, list[str]]
) -> dict[str, Any]:
    return {"entries": list_entries()}


def _template_library_save_payload(
    state: Any, body: dict[str, Any]
) -> dict[str, Any]:
    subject = _body_required_str(body, "subject")
    name = _body_required_str(body, "name")
    levels = _parse_template_levels(body)
    overwrite = _body_bool(body, "overwrite", default=False)

    with state.mutation_lock:
        root = mcp_ops.resolve_subject(subject, state.data_root)
        session = Session(root)
        try:
            entry = save_entry(
                session, name, levels, overwrite=overwrite
            )
        except TemplateLibraryConflictError as exc:
            raise ApiError(409, str(exc), str(exc)) from exc
        except ValueError as exc:
            raise ApiError(400, str(exc), str(exc)) from exc
    return {"ok": True, "entry": entry}


def _entry_templates_for_level(
    entry: dict[str, Any], level: str
) -> tuple[list[Template], Template | None]:
    raw_items = entry.get("templates", {}).get(level, [])
    variants: list[Template] = []
    active: Template | None = None
    if not isinstance(raw_items, list):
        return variants, active
    for payload in raw_items:
        if not isinstance(payload, dict):
            continue
        try:
            template = Template.from_dict(level, payload)
        except (KeyError, TypeError, ValueError, AttributeError, IndexError):
            continue
        variants.append(template)
        if payload.get("active") is True:
            active = template
    return variants, active


def _template_library_import_payload(
    state: Any, body: dict[str, Any]
) -> dict[str, Any]:
    subject = _body_required_str(body, "subject")
    entry_id = _body_required_str(body, "entry_id")
    levels = _parse_template_levels(body)
    overwrite_existing = _body_bool(
        body, "overwrite_existing", default=False
    )

    with state.mutation_lock:
        target_root = mcp_ops.resolve_subject(subject, state.data_root)
        entry = get_entry(entry_id)
        if entry is None:
            raise ApiError(
                404,
                f"template library entry not found: {entry_id}",
                f"entry_id={entry_id!r}",
            )
        target_session = Session(target_root)

        def source_provider(level: str):
            return _entry_templates_for_level(entry, level)

        imported, skipped = _import_variants_into_target(
            state,
            target_root,
            target_session,
            levels,
            source_provider,
            overwrite_existing=overwrite_existing,
            history_label=f"导入模板（来自模板库 {entry.get('name', '')}）",
        )
        return {
            "ok": True,
            "subject": target_root.name,
            "source_subject": str(entry.get("name", "")),
            "entry_id": str(entry.get("id", "")),
            "entry_name": str(entry.get("name", "")),
            "imported": imported,
            "skipped": skipped,
            "templates": _templates_payload(target_session),
        }


def _template_library_delete_payload(
    state: Any, body: dict[str, Any]
) -> dict[str, Any]:
    entry_id = _body_required_str(body, "id")
    with state.mutation_lock:
        deleted = delete_entry(entry_id)
        if not deleted:
            raise ApiError(
                404,
                f"template library entry not found: {entry_id}",
                f"entry_id={entry_id!r}",
            )
        entries = list_entries()
    return {"ok": True, "entries": entries}
