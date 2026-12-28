# Tauri/React Migration — Phase 2 Goals (web parity + packaging)

Phase 1 delivered the React/TS frontend, local Python API sidecar, Tauri v2 shell, uv-managed
Python env, core navigation/canvas/placement/save/confirm/delete/full-missing/template-select,
and frontend polish. Phase 2 closes the remaining authoring/workflow gaps and prepares a
distributable desktop app. The old PySide6 UI is deprecated and will not receive further
compatibility work; remove/retire it once parity is verified.

## A. Backend API additions (`src/lumbarlabel/api/**`, `tests/test_api_server.py`)

All endpoints reuse existing core modules. Add tests for every endpoint.

### Template authoring
- `POST /api/templates` body:
  `{ subject, series, frame, vertebra, contour: [[x,y],...], arc_indices: [i,j], long_arc?: bool,
     sign?: int }`
  - Build with `Template.build(vertebra, contour, ordered_arc_indices, source_image=f"{series}/{frame}", sign=...)`.
  - `arc_indices` are two contour vertex indices; server resolves short/long arc with
    `geometry.arc_indices` and `long_arc`.
  - Use `Session.save_template` (same source variant overwrites/version increments per existing core rules).
  - Validate contour (>=3 finite points, non-degenerate), indices, sign in {-1,1}.
  - Return `{ ok: true, template: <full template summary incl. contour/centroid/endplate>,
    templates: <all templates map> }`.
- `POST /api/templates/delete` body `{ subject, vertebra, source_image }` -> delete that variant using
  `Session.delete_template`; return `{ ok: true, templates }` (404 if not found).
- `POST /api/templates/select` already exists.

### Visibility / missing
- Extend `POST /api/missing` to support:
  - Full missing (existing): position/direction `missing` or `not_attempted` -> MissingRecord, removes measurement.
  - Direction-only missing: position `measured`, direction `missing|not_attempted` -> preserve
    measurement contour/centroid, set `direction_status`, `missing_reason`, `missing_note`, save.
  - Accept `position`/`position_status`, `direction`/`direction_status`, `reason`, `note`,
    `review_state` (default draft for Web edits? use confirmed for human explicit dialog? support both).
- `POST /api/missing/clear` body `{ subject, series, frame, vertebra, repeat? }` -> clear missing
  record and restore `measurement.direction_status="measured"`/`position_status="measured"` if
  measurement remains; save; return frame_detail.

### Batch / carry
- `POST /api/measurements/batch_apply` body `{ subject, series, frame, vertebra, count }`:
  Replicate controller.batch_apply semantics without Qt: upcoming frames in series, seed current
  measurement or previous frame measurement (else center default), skip existing vertebra annotation
  or missing, interpolate between seed and confirmed anchor transforms when present, otherwise copy
  seed; write draft measurements; return `{ ok, created, skipped, failed, anchors: [frame names],
  frame: <current frame_detail> }`.
- `POST /api/measurements/carry` body `{ subject, series, frame }`: copy all vertebrae from previous
  frame where current frame lacks measurement+missing; copied review_state draft; return result + frame_detail.

### Branches
- `GET /api/branches?subject=&series=` -> `{ subject, series, branches: [{...to_dict, label}] }`
- `POST /api/branches` body `{ subject, series, action, phase, start, end, index?: int }`:
  append or update branch at index; validate action in core.series.ACTIONS, phase in PHASES, and
  start/end frame stems exist in series; save via Session.save_series_meta; return branches list.
- `POST /api/branches/delete` body `{ subject, series, index }` -> delete branch and save; return branches.

### QC / export
- `GET /api/qc?subject=&limit=100` -> `{ subject, count, issues: [issue.to_dict(), ...] }` using `scan_subject_qc`.
- `GET /api/export?subject=&format=csv|labelme|branches|all` -> create exports with existing
  `core.export` functions into a temp dir, stream a ZIP (`application/zip`,
  `Content-Disposition: attachment; filename="<subject>_export.zip"`), clean temp dir after read.

### Blind repeats (optional `repeat` parameter)
- Add optional `repeat` (e.g. `R2`) to `/api/context`, `/api/image`, `/api/measurements/save`,
  `/api/measurements/confirm`, `/api/measurements/delete`, `/api/missing`, `/api/missing/clear`.
  When present use `Session.open_repeat(path, repeat, w, h)` for loading/saving; response context
  includes `active_repeat` and `repeat_ids`. Existing behavior (no repeat) unchanged.
- `GET /api/repeats?subject=&series=&frame=` -> `{ subject, series, frame, repeat_ids }`
- `GET /api/repeats/compare?subject=&series=&frame=&repeat=R2` -> `compare_frames(primary, repeat)`.
- `GET /api/repeats/aggregate?subject=` -> `aggregate_repeatability(root)`.

## B. Frontend parity (`frontend/**`)

Use installed Apple design skill principles; keep macOS-native visual polish. Add:
- **Template authoring mode**: from template card / toolbar, start creating a template for the
  active vertebra on the current frame: click polygon vertices, close (click first/double-click/Enter),
  drag vertices, Alt+click edge insert / Alt+click vertex delete, Backspace/undo; select upper endplate
  two contour points (click, optional Tab/X short/long arc), show highlighted arc/fitted line/centroid/
  direction/flip sign; Save template (POST /api/templates) or Cancel/Esc. Edit existing active template
  by loading its contour/arc on its source frame (navigate/load matching source frame via series/frames
  API) and saving; delete active variant (POST /api/templates/delete). Keep existing placement mode intact.
- **Partial visibility/missing dialog**: position + direction selects, reason, note, clear/restore;
  call `/api/missing` and `/api/missing/clear`; display direction missing labels on canvas/table.
- **Batch apply / carry**: dialogs for next N frames and carry previous frame; call endpoints and reload.
- **Branches UI**: list/add/edit/delete branches from filmstrip/branch panel; use branch endpoints.
- **QC dialog**: fetch `/api/qc`, table/list with issue details and jump to frame.
- **Export menu**: buttons for CSV/LabelMe/branches/all download via `/api/export?format=...`.
- **Blind repeats UI** (minimal complete path): start/enter repeat ID (e.g. R2), annotate/edit/
  confirm/delete/missing within repeat (pass `repeat` param), return to primary, compare repeat
  and aggregate summary dialogs using repeat endpoints; ensure primary/repeat isolation.
- Update Vitest tests for new geometry/state/helpers; run build/test; browser smoke with temp copy
  (do not touch real data); clean temp artifacts.

## C. Packaging & security (`src-tauri/**`, `scripts/build_sidecar.ps1`, setup docs)

- Build Python API sidecar as standalone executable using PyInstaller (already in dev group):
  - Script `scripts/build_sidecar.ps1` builds onefile/onedir `lumbarlabel-api.exe` (include
    `src/lumbarlabel/api`, core modules, PIL/numpy; hidden imports as needed) into
    `src-tauri/bin/` or `src-tauri/resources/`.
  - Verify built exe starts API (`--data-root`, `--port`), `/api/health` 200.
- Update Rust sidecar resolution:
  1. `LUMBARLABEL_API_SIDECAR` explicit exe path;
  2. bundled resource exe next to Tauri executable / resource_dir (Windows `.exe`);
  3. dev fallback: uv `.venv` python `-m lumbarlabel.api` as today.
  Spawn bundled sidecar without Python args; pass `--host`, `--port`, `--data-root`; keep health check/cleanup.
- When no API static needed (Tauri embeds frontend), sidecar only serves API.
- Tauri bundle config includes the sidecar resource; ensure `tauri build` can produce installer
  (`--bundles nsis` or default; test generated artifact path/size) and that built app launches using
  the packaged sidecar even with no repo Python env (document how verified; if bundling cannot complete,
  report exact blocker).
- Tighten CSP from null: allow self, `connect-src 'self' http://127.0.0.1:8765 http://localhost:8765`,
  `img-src 'self' http://127.0.0.1:8765 data: blob:`, `style-src 'self' 'unsafe-inline'`,
  `script-src 'self'`; keep inline styles working. Update docs/tauri_setup.md and README.
- Note: per-launch token auth is a follow-up if not completed; loopback-only + CSP remains required.

## D. Deprecate Qt UI (after parity verified)

- Mark PySide6 UI deprecated; remove active fallback entrypoint/docs references; do not add features there.
- Do not delete Qt code until Phase 2 parity tests/visual checks pass; lead will decide removal commit.

## Verification gate

- `uv run pytest -q` all green (including new API tests).
- `npm --prefix frontend run build` and `npm --prefix frontend run test` green.
- `cargo check` / `tauri build` green; built Tauri app launches and sidecar health OK.
- Browser/Tauri screenshots inspected for main authoring, dialogs, repeat, QC/export flows.
