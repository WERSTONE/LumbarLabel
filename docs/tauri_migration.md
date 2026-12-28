# Tauri + React/TS + Python sidecar migration

## Goals

- Keep all Python core logic (`src/lumbarlabel/core/*`), MCP server, store safety, confirmed protection,
  geometry and tests unchanged.
- New web frontend in `frontend/` (React + TypeScript + Vite), styled as a clean macOS native dark app.
- Tauri v2 shell in `src-tauri/` launches the Python API sidecar and bundles/serves the frontend.
- MVP keeps: subject/series/frame navigation, enhanced image display, pan/zoom, existing measurement
  overlays, template placement/move/rotate/scale, draft save, confirm, delete, missing mark, filmstrip,
  inspector, empty state and keyboard shortcuts.

## Python sidecar API (`src/lumbarlabel/api/server.py`)

Bind `127.0.0.1` only. Use Python stdlib HTTP server (no new deps). Set CORS headers (`*`) and handle
OPTIONS. All JSON responses are UTF-8. Errors return `{ "error": "...", "detail": "..." }` with HTTP 4xx/5xx.
CLI: `python -m lumbarlabel.api --host 127.0.0.1 --port 8765 --data-root <dir> [--static frontend/dist]`.
The server may also serve static frontend files when `--static` is given.

### Endpoints

- `GET /api/health` -> `{ ok: true, version: string, data_root: string }`
- `GET /api/subjects` -> `{ subjects: [{ name, path, series: [{name,kind,count}], total_images }] }`
- `GET /api/series?subject=0001` ->
  `{ subject, series: [{name, kind, count, first, last}] }`
- `GET /api/frames?subject=0001&series=<name>&offset=0&limit=5000&status=` ->
  `{ subject, series, kind, count, offset, frames: [{name, stem, status}] }`
  (`status`: none | partial | draft | confirmed; default no filter)
- `GET /api/context?subject=0001&series=<name>&frame=<file>` ->
  `{ subject, series, frame, frame_stem, kind, frame_index, frame_count, image_size: [w,h],
     frame_status, unrecorded: [...], annotations: { [vertebra]: summary }, missing: { ... },
     templates: { [vertebra]: [templateSummary...] },
     frame_detail: { width, height, image, updated_at,
                     vertebrae: { [vertebra]: measurement.to_dict() },
                     missing: { [vertebra]: record.to_dict() } } }`
  `templateSummary` includes version, source_image, active, angle_deg, sign, area_px2,
  linear_size_px, centroid, bbox, endplate { angle_deg, sign, arc_points } and full `contour`
  for client-side overlay rendering. Each template variant must include its contour/centroid/endplate.
  Measurement dict is `Measurement.to_dict()` plus `vertebra`.
- `GET /api/image?subject=0001&series=<name>&frame=<file>&mode=display|raw&invert=0|1&enhance=1&denoise=0&temporal_window=0`
  -> image bytes (`image/png` for display, original content type/bytes for raw). Display mode uses the
  same width/height as original and `imaging.normalize_display`; cache in memory if easy.
- `POST /api/resolve` body:
  `{ subject, series, frame, vertebra, candidate: {cx,cy,lam,phi_deg | bbox | quad | endplate_points, ...},
     template_version?, template_source? }`
  -> `{ candidate: {vertebra,cx,cy,lam,phi_deg,angle_deg,sign,area_px2,contour,centroid,
       bbox,endplate_points,input_mode,lam_clamped,template_version,template_source} }`
  Use the same `candidate_from_bbox/quad/endplate_points` / `_resolve_candidate` semantics as MCP.
- `POST /api/measurements/save` body:
  `{ subject, series, frame, vertebra, transform: {cx,cy,lam,phi_deg},
     sign?: int, template_version?: int, template_source?: string,
     review_state?: "draft"|"confirmed" (default "draft"), source?: string (default "web") }`
  -> `{ ok: true, measurement: {...measurement.to_dict(), vertebra}, frame: {...frame_detail...} }`
  If existing annotation is confirmed and request tries to overwrite with draft, return 409 unless
  `overwrite_confirmed: true`. Human confirm allowed.
- `POST /api/measurements/confirm` body `{ subject, series, frame, vertebrae?: string[] }`
  -> confirms listed vertebrae (or all current vertebrae/missing when omitted), saves, returns frame_detail.
- `POST /api/measurements/delete` body `{ subject, series, frame, vertebra }`
  -> removes measurement/missing for vertebra and saves; returns frame_detail.
- `POST /api/templates/select` body `{ subject, series?, frame?, vertebra,
    template_version, template_source }` -> activates a template variant for the subject
  (persisted in `.anno/templates.json`) and returns the selected variant + templates map.
- `POST /api/missing` body `{ subject, series, frame, vertebra, reason?, note?,
    position?, direction?, review_state?: "draft"|"confirmed" (default "confirmed") }`
  -> saves MissingRecord, returns frame_detail.
- `GET /api/template_atlas?subject=0001&template_version=1&template_source=` optional; not required MVP.

Safety:
- Reuse `Session`, `SubjectStore`, `Measurement`, `Template`, `MissingRecord`, `scan_subject`,
  `geometry`, `imaging`, `guidance.edge_score`, `mcp_ops` helpers. Do not reimplement geometry.
- Keep path resolution safe (`resolve_subject` style: subject under data_root only unless env
  `LUMBARLABEL_ALLOW_ANY_PATH=1`). No writes to image files.
- Concurrency: short-lived Session per request is fine; external MCP writes should be visible after reload.

## Frontend (`frontend/`)

React 19? (or 18) + TypeScript + Vite. No heavy component framework; CSS variables design tokens,
system font stack (`-apple-system, BlinkMacSystemFont, "SF Pro Text", "Segoe UI", "Microsoft YaHei UI", sans-serif`),
dark macOS surfaces, system accent colors, traffic-light custom titlebar. API base: `/api` by default
(Vite dev proxy to `http://127.0.0.1:8765`); allow `VITE_API_BASE` override.

Required MVP UX:
- Left sidebar: subjects/series/frame list with status dots, search/filter, current frame highlighted.
- Unified titlebar: traffic lights (Tauri window controls when in Tauri, no-op/decorative in browser),
  document context, menus or simple action buttons.
- Toolbar: placement modes, invert/overlay/crosshair, fit; compact responsive.
- Main canvas: enhanced image (`/api/image`), pan/zoom around cursor, high-DPI crisp, overlay confirmed
  (green), draft (cyan/yellow), selected (system blue/yellow highlight), labels; template placement
  click, drag move, rotate (R/handle), scale (S/handle), wheel modifiers or inspector controls;
  keyboard delete/confirm/escape.
- Right inspector: readout card, current frame measurement table (vertebra, angle, lambda, template,
  status), template card with active variant/selector/preview, save draft / confirm / delete / missing actions.
- Bottom filmstrip: virtualized/scrollable thumbnails (use raw/display thumbnail endpoint or CSS img
  thumbs from `/api/image?mode=display`), branch bar optional if series meta present.
- Empty state: clean macOS card; if subjects exist, allow picking one from `/api/subjects`.
- Reload (F5) fetches context again; show toast/status; loading/error states; unsaved changes warning optional.
- All labels Chinese consistent with existing app; validated keyboard focus states.

Geometry TS: `similarity_apply` must match Python:
`p' = (cx,cy) + lam * R(phi) * (p - template.centroid)`, angle_abs = wrap(template.angle_deg + phi_deg),
area = template.area_px2 * lam^2. Add TS unit tests for this.

## Tauri (`src-tauri/`)

Tauri v2 (`tauri = "2"`, `tauri-build = "2"`). Config:
- productName "LumbarLabel", identifier "com.lumbarlabel.desktop"
- window 1440x920 min 1024x640, `decorations: false` (custom HTML titlebar), initial visible.
- `build.frontendDist: "../frontend/dist"`, `build.devUrl: "http://localhost:5173"`,
  `beforeDevCommand: "npm --prefix frontend run dev"`, `beforeBuildCommand: "npm --prefix frontend run build"`.
- Rust setup launches Python sidecar: prefer `LUMBARLABEL_PYTHON` env or the uv-managed repo `.venv` (created by `uv sync`),
  `-m lumbarlabel.api --host 127.0.0.1 --port 8765 --data-root <LUMBARLABEL_DATA_ROOT or D:/lumber/data/raw>` via the uv-managed `.venv\Scripts\python.exe`,
  env `PYTHONPATH=<repo>/src`; wait for `/api/health` up to ~8s; keep child handle and kill on exit.
  If sidecar fails, still show window with a clear error? Or log; frontend shows API unavailable.
- Capabilities allow core window actions (minimize/maximize/close/startDragging) for `main` window.
- Include `src-tauri/icons/icon.ico`/`icon.png` simple placeholder if needed for config; can generate with Python/Pillow.
- Root helper scripts: `run-web.ps1` (start API + Vite or build preview) and `run-tauri.ps1`.

Note: Rust 1.101.0, VS Build Tools 2022 (MSVC x64), WebView2, `@tauri-apps/cli` 2.13.1 and Pillow 13 were installed in the current Windows environment; `cargo check`, `tauri build --debug --no-bundle` and launching the built desktop binary with the Python sidecar were verified. Installer bundling/Python runtime packaging remains future work.

## Verification

- Python: `uv sync --extra mcp --dev` then `uv run pytest -q` (existing tests + new API tests).
- Frontend: `npm --prefix frontend run build`, `npm --prefix frontend run test` (if Vitest configured).
- Browser visual check: run API (`python -m lumbarlabel.api --port 8765 --static frontend/dist`) and use
  Edge/Playwright or Vite dev server to inspect 1440x920 and ~1024x640, including empty state.
- Tauri build unverified due missing Rust; provide exact prerequisites/commands.
