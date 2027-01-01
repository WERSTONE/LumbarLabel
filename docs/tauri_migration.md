# LumbarLabel Architecture & Local API Contract

## Topology

```text
frontend/ (React 19 + TS + Vite) --HTTP /api--> backend/crates/lumbarlabel-api/ (Rust HTTP sidecar)
                                                     │ reuses core, short-lived Session
                                                     ▼
backend/crates/lumbarlabel-core/ (geometry, models, store, session, imaging, export, qc, tracking, mcp_ops, agent modules)
backend/crates/lumbarlabel-mcp/ (standalone stdio MCP server over core)
src-tauri/ (Tauri v2 shell: serves frontend/dist, spawns/cleans sidecar)
```

The backend was migrated from the former Python implementation to this Rust workspace; the HTTP
contract below stays unchanged.

- Frontend: React 19 + TypeScript + Vite, dark desktop UI, custom traffic-light titlebar,
  API base `/api` (overridable via `VITE_API_BASE`). Geometry TS mirrors the Rust core:
  `p' = (cx,cy) + lam * R(phi) * (p - template.centroid)`, angle `wrap(template.angle_deg + phi_deg)`,
  area `template.area_px2 * lam^2`.
- Rust API (`lumbarlabel-api`): binds `127.0.0.1` only; tokio/axum HTTP server; UTF-8 JSON; errors
  `{ "error": "...", "detail": "..." }` with 4xx/5xx. When `LUMBARLABEL_API_TOKEN` is set, every
  `/api/*` request except `/api/health` requires `X-LumbarLabel-Token` or `?token=` (constant-time
  check, 401 on failure). CORS reflects only loopback/Tauri origins.
- MCP server (`lumbarlabel-mcp`): standalone Rust stdio binary reusing `lumbarlabel-core`; see
  [`mcp.md`](mcp.md).
- Tauri shell: window controls only (custom titlebar); generates a random per-launch token and
  chooses a free loopback port, spawns the sidecar with `LUMBARLABEL_API_TOKEN`, exposes
  `get_api_config` to the frontend, forwards logs and kills its sidecar tree on exit (Job Object).
  See [`tauri_setup.md`](tauri_setup.md) for resolution order, build, and packaging.

## Sidecar CLI and static serving

```text
backend/target/release/lumbarlabel-api(.exe) --host 127.0.0.1 --port 8765 --data-root <dir> [--static frontend/dist] [--log-level INFO]
```

For development, build/run `backend/target/debug/lumbarlabel-api(.exe)` (or
`cargo run --manifest-path backend/Cargo.toml -p lumbarlabel-api -- ...`). With `--static`, the server
serves `frontend/dist` and SPA fallback at `/`. Data root lookup for the Rust API and Tauri shell is
`LUMBARLABEL_DATA_ROOT` first; otherwise the directory selected in Settings (persisted in the
user config directory's `settings.json`, Windows `%APPDATA%\LumbarLabel`, Linux
`$XDG_CONFIG_HOME/lumbarlabel` or `~/.config/lumbarlabel`); otherwise `~/Documents/LumbarLabel` on
both Windows and Linux. The legacy `~/.lumbarlabel` path is no longer read or migrated.
`run-web.ps1` / `run-web.sh` build the debug Rust API and use `LUMBARLABEL_DATA_ROOT` or the same
documents default; the installed app can switch the root at runtime through
`POST /api/settings/data_root` (see `/api/settings/data_root`). Subjects must reside under the
data root unless `LUMBARLABEL_ALLOW_ANY_PATH=1`. Source images are never modified; annotation persistence goes
through `Session` / `SubjectStore` under `.anno/`. MCP render previews live in the system temp
directory (`lumbarlabel_mcp`, auto-pruned), and exports generate temporary/output ZIP files.

## HTTP API contract

All endpoints are under `/api`. When token auth is enabled, send `X-LumbarLabel-Token` (or
`?token=`) except for `/api/health`. `context`, `image`, `measurements/save|confirm|delete`,
`measurements/batch_apply`, `measurements/carry`, `missing`, and `missing/clear` accept optional
`repeat=<id>` for blind repeat copies (uses `Session.open_repeat`; context returns
`active_repeat` and object-wide `repeat_ids`). Mutating endpoints return updated `frame_detail`
where applicable.

### GET

| Endpoint | Purpose / key params |
| --- | --- |
| `/api/health` | `{ ok, version, data_root, data_root_error }`（数据目录不可访问时 `ok:false` 并给出错误） |
| `/api/mcp/config?client=claude\|cursor\|vscode\|generic` | Generate copy/pasteable MCP stdio config (`command/args/env/config/config_json/config_paths/mode/warnings`; no keys/secrets) |
| `/api/analytics/curves?subject=&series=&repeat=` | Read-only per-frame angle/lambda/centroid series, QC issues (effective thresholds/ignores) and thresholds for the curve dashboard |
| `/api/qc/settings?subject=` | Per-subject QC thresholds and ignored issue list |
| `/api/template-library` | List shared local template library entries (stored in config dir `template_library.json`) |
| `/api/settings/scan?path=` | Read-only data-root scan (defaults to current root): never creates directories/`.anno`; returns `exists/is_dir/readable/writable`, subject/series/image counts and up to 50 subject summaries |
| `/api/backup?subject=` | Read-only annotation health and backup list: `health.issues` reports `invalid_json`/`quarantined` without renaming files; `backups`/`last_backup` from `.anno/backups/*.zip` |
| `/api/subjects` | Subjects with series summaries and image counts |
| `/api/series?subject=` | Series list (`name`, `kind`, `count`, `first`, `last`) |
| `/api/frames?subject=&series=&offset=&limit=&status=&repeat=` | Paged frame list + status (`none/partial/draft/confirmed`) and `drafts`/`ai_drafts` counts; with `repeat`, reads repeat-scoped statuses only |
| `/api/context?subject=&series=&frame=&repeat=` | Image size, status, annotations/missing, templates, frame detail, `previous_frame`/`previous_annotations` (same repeat scope, for onion skin) |
| `/api/image?subject=&series=&frame=&mode=display\|raw&invert=&enhance=&denoise=&temporal_window=&repeat=&max_size=` | PNG display image or raw bytes (in-memory cache); optional `max_size` 32–512 returns a downscaled thumbnail cached separately |
| `/api/templates?subject=` | Read all template variants and active template per vertebra for a subject |
| `/api/template_atlas?subject=&template_version=&template_source=` | Render template atlas image |
| `/api/branches?subject=&series=` | Series action branches |
| `/api/qc?subject=&series=&repeat=&limit=` | QC issues from `scan_subject_qc` (`limit` 1–5000, default 1000; repeat scope scans repeat frames only); response `{subject, count, total, truncated, issues}` |
| `/api/export/summary?subject=&series=&frame_start=&frame_end=` | Read-only preflight counts for frames/measurements/missing, confirmed vs draft and AI draft counts (primary annotations only); optional series/frame range scope |
| `/api/export/history?subject=&limit=` | Recent export history (config dir `export_history.json`; subject optional, limit 1–100) |
| `/api/review/queue?subject=&repeat=&series=&kind=&limit=&offset=` | Pending draft queue; `subject` omitted = global across subjects (items carry `subject`), `repeat` requires `subject` and scans only that repeat; `kind` is `all` / `ai` / `manual` / `missing` and filters before pagination; `limit` 1–2000 default 500, `offset` >= 0; `counts` reflect the current subject/repeat + series filter; response has `items`, `offset`, `total`, `truncated` |
| `/api/export?subject=&format=csv\|labelme\|branches\|all&confirmed_only=0\|1&series=&frame_start=&frame_end=` | ZIP download (`Export`/`LabelMe`/branch files); optional series/frame range scope; `confirmed_only=1` excludes draft/AI records; `format=all` includes `summary.json`; successful exports append export history with the same format/confirmed-aware filename returned in `Content-Disposition`; LabelMe uses filename-safe names on duplicate stems |
| `/api/export/qc-report?subject=` | Self-contained printable HTML QC report (frame/record stats, QC issues, repeatability summary, notes; always all records, ignores export scope/confirmed filter); safe subject filename matches export history |
| `/api/repeats?subject=&series=&frame=` | Object-wide repeat IDs across all frames of the subject; `series` and `frame` remain required for compatibility but do not limit the list |
| `/api/repeats/compare?subject=&series=&frame=&repeat=&allow_empty=0\|1` | Frame comparison primary vs repeat; object-level repeat with no file on this frame compares as empty copy; `allow_empty=1` also allows a valid repeat ID with no files yet (baseline comparison) |
| `/api/repeats/aggregate?subject=` | Subject repeatability aggregate |
| `/api/history?subject=` | Undo/redo availability and labels for the subject (sidecar session history); undo/redo return 409 if files changed externally since the snapshot |
| `/api/history/log?subject=` | History timeline entries with timestamps/states, optional `series`/`frame` context and current position |
| `/api/agent/config` | Read built-in assistant config (never returns API key; `has_api_key`/`key_source` only) |
| `/api/agent/jobs?subject=&limit=` | List in-memory assistant jobs for a subject |
| `/api/agent/jobs/<id>?after=` | Poll job status/events/result/preview metadata; includes `step_limit_reached` flag |
| `/api/agent/jobs/<id>/preview` | Latest render preview PNG (memory only) |
| `/api/agent/track_preflight?subject=&series=&frame=&frame_count=` | Read-only track target preview; non-empty `repeat` returns 400 (blind mode disables batch tracking) |

### POST

All `POST /api/*` requests must use `Content-Type: application/json`. Requests carrying a disallowed `Origin` are rejected (403); requests with no `Origin` (local scripts/tests) are allowed when token auth permits them.

| Endpoint | Purpose / body highlights |
| --- | --- |
| `/api/resolve` | Resolve candidate (`cx/cy/lam/phi_deg`, `bbox`, `quad`, or `endplate_points`) to full contour metadata; same semantics as MCP. |
| `/api/guidance/suggest` | Read-only edge-fit translation hint for a candidate transform; returns `dx/dy/gain` and never writes annotations. |
| `/api/measurements/save` | Save measurement (`review_state` default `draft`, `source` default `web`); any existing confirmed record for the vertebra requires `overwrite_confirmed: true` regardless of requested `review_state`, else 409. |
| `/api/measurements/confirm` | Confirm listed `vertebrae` (or all current records) and save; only flips `review_state` and backfills empty derived `edge_score`, never changes geometry. |
| `/api/measurements/delete` | Delete measurement/missing for a vertebra; 409 on confirmed record unless `overwrite_confirmed: true`. |
| `/api/measurements/batch_apply` | Apply/carry next `count` frames with anchor interpolation; skips existing records by default; optional `overwrite_drafts: true` replaces existing draft measurements while confirmed records and missing records remain skipped; `all_templates: true` applies all active templates in one undoable mutation. |
| `/api/measurements/batch_preview` | Read-only preview for batch apply (same body incl. `overwrite_drafts`): returns per-frame `planned`/`overwritten`/`skipped` levels, skip reasons (`existing/confirmed/missing`), `total_planned/total_overwritten/total_skipped` |
| `/api/measurements/carry` | Copy missing vertebrae from previous frame as drafts. |
| `/api/missing` | Save/update `MissingRecord` (full or direction-only; `position`/`direction`, `reason`, `note`, `review_state`; new records default confirmed for compatibility, but replacing/modifying confirmed measurement/missing requires `overwrite_confirmed: true`). |
| `/api/missing/clear` | Clear missing record and restore measured status where applicable; clearing confirmed missing or confirmed measurement missing fields requires `overwrite_confirmed: true` (body bool). |
| `/api/templates` | Create/update template variant from `contour` + `arc_indices` (`long_arc`, `sign`) on source image. |
| `/api/qc/settings` | Update per-subject QC thresholds (`angle_threshold`, `shift_ratio`, `lam_ratio`, `edge_threshold`) |
| `/api/qc/ignore` / `/api/qc/ignore/clear` | Ignore a single QC issue (series/frame/vertebra/kind, optional note) or clear all ignores |
| `/api/history/jump` | Jump history to `{subject, position}` (applied-entry count), validating external modification per step |
| `/api/template-library/save` | Save current subject templates snapshot to shared library (`subject/name/vertebrae?/overwrite?`) |
| `/api/template-library/import` | Import a library entry into a subject (`subject/entry_id/vertebrae?/overwrite_existing?`), recorded in undo history |
| `/api/template-library/delete` | Delete a shared library entry by `id` |
| `/api/templates/import` | Import template variants from `source_subject` into `subject` for selected `vertebrae`; `overwrite_existing` replaces same-source variants by default skip; recorded in undo history |
| `/api/templates/delete` | Delete template variant by `source_image`. |
| `/api/templates/select` | Activate template variant for subject (`template_version`, `template_source`). |
| `/api/branches` | Create/update branch (`action`, `phase`, `start`, `end`, optional `index`). |
| `/api/branches/delete` | Delete branch by `index`. |
| `/api/repeats/delete` | Delete all files of a blind repeat ID across the subject (including `.bak`/`.lock` sidecars; undo restores from snapshot); repeat IDs validated `[A-Za-z0-9._-]{1,64}`. |
| `/api/settings/data_root` | Switch active data root (`data_root`); creates the directory if needed, persists it to the user config directory's `settings.json`, updates the running sidecar, and returns `{ok, data_root}`. |
| `/api/backup/create` | Create a zip backup of active annotation files under the subject's `.anno/backups/` (raw images untouched) |
| `/api/backup/restore` | Restore `{subject, name}` from a backup; requires `overwrite_confirmed: true`, creates a safety backup and undo history entry |
| `/api/history/undo` / `/api/history/redo` | Restore previous/next file snapshot; validates current files match expected snapshot, returns 409 on external modification and keeps history. |
| `/api/agent/config` | Update built-in assistant config (never returns API key); changing `base_url` without a new `api_key` automatically clears the saved key. |
| `/api/agent/test` | Test an OpenAI-compatible endpoint (`/models`); error strings redact API keys; base_url override different from saved endpoint never falls back to saved key. |
| `/api/agent/test_capabilities` | Optional endpoint/model/key overrides; tests vision + tool calling with a tiny synthetic image; errors redacted; same no-fallback key rule. |
| `/api/agent/jobs` | Create in-memory assistant job (`annotate_vertebra`, `annotate_frame`, `review`, `track_frames` with `frame_count`; repeat disables track_frames). |
| `/api/agent/jobs/<id>/cancel` | Request cancellation; in-flight provider HTTP connections/sockets are closed promptly |
| `/api/agent/jobs/<id>/retry` | Retry a terminal job (creates a new job with `retry_of`); 409 while still running, 404 if unknown |

## Conventions and safety

- Reuse core helpers (`Session`, `SubjectStore`, `geometry`, `imaging`, `mcp_ops`); never
  reimplement geometry. Each request uses a short-lived `Session` so external MCP writes are
  visible on the next read.
- Candidate modes are mutually exclusive: standard transform, `bbox` (rotated-template bbox
  least-squares fit; omitted `endplate_angle_deg` defaults `phi_deg=0`), `quad` (order
  superior-anterior, superior-posterior, inferior-posterior, inferior-anterior), or
  `endplate_points` (superior endplate endpoints). Multiple variants require explicit
  `template_version` + `template_source`.
- Confirmed annotations are protected; `overwrite_confirmed: true` is required to overwrite,
  update, replace, or delete any confirmed measurement/missing record. MCP/Agent writes are
  always `source="llm"` and `review_state="draft"`; only human/Web confirm promotes them.
- Blind/repeat isolation is enforced end-to-end: `/api/frames`, `/api/context`, onion skin, writes,
  review queue, QC, Agent tool allowlist/preflight, and MCP tools with explicit `repeat` read/write
  only that repeat and never fall back to primary annotations. Frontend disables main export and
  template edits while in blind mode. MCP calls without `repeat` retain legacy primary behavior;
  blind hosts must pass `repeat` explicitly.
- `context` includes a `history` summary (`can_undo/can_redo`, labels). The sidecar keeps up to 30
  undo entries per subject in memory, snapshotting affected frame/template/branch/repeat files
  before and after successful mutations. History is process-local and does not include writes made
  by external MCP clients; undo/redo compare current files with the expected snapshot and return
  409 on external modification. Batch apply/carry and restore take per-file locks.
- Blind isolation applies to frame lists and onion-skin context as well: when `repeat` is supplied,
  `/api/frames` and `/api/context.previous_annotations` read only that repeat's files and never fall
  back to primary annotations. Export summary and export ZIP scan primary annotations only.
- Edge guidance (`guidance.suggest_translation`) is advisory (`applied: false`, read-only); applying
  a suggestion only adjusts the in-memory candidate and still requires explicit save/confirm.
- Source images are never modified. Annotation backups live under the subject `.anno/backups/`
  directory and contain only active annotation JSON; restore requires explicit `overwrite_confirmed: true`,
  creates a safety backup first, and records an undo history entry. Health scans (`/api/backup`,
  `/api/settings/scan`) are strictly read-only and never quarantine/rename files.
- Read paths (GET endpoints, `Session`, `SubjectStore`) do not create `.anno`/`frames`/`repeats`
  directories and never rename corrupt JSON; writes create directories lazily and preserve corrupt
  files as `.corrupt-*` before replacing. Same-stem different-extension images in one series use
  extension-qualified annotation/repeat filenames; non-colliding images keep the legacy path.
- Per-subject QC settings and ignores live in `.anno/qc_settings.json`; shared template library
  lives in the config directory `template_library.json`; export history lives in
  `export_history.json`. All writes are atomic with unique temp files.
- Built-in agent jobs reuse `core/mcp_ops` with their own safety wrapper: draft-only writes,
  confirmed protection, never overwrites existing human/non-LLM drafts, read-only tool allowlist
  for `review`, repeat/blind isolation (no `get_qc_issues`/`track_from_previous` in repeat),
  max steps/timeout/cancel, explicit `step_limit_reached` snapshot flag, latest preview in memory,
  and grouped undo history per run. Agent config/endpoints inherit loopback + token auth and CORS
  rules; API keys are never returned by the API or written to logs, and provider error strings are
  redacted. See [`agent.md`](agent.md).
