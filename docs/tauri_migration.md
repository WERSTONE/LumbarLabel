# LumbarLabel Architecture & Local API Contract

## Topology

```text
frontend/ (React 19 + TS + Vite) --HTTP /api--> src/lumbarlabel/api/ (stdlib HTTP sidecar)
                                                     │ reuses core, short-lived Session
                                                     ▼
src/lumbarlabel/core/ (geometry, models, store, session, imaging, export, qc, tracking, mcp_ops)
src-tauri/ (Tauri v2 shell: serves frontend/dist, spawns/cleans sidecar)
```

- Frontend: React 19 + TypeScript + Vite, macOS-style dark UI, custom traffic-light titlebar,
  API base `/api` (overridable via `VITE_API_BASE`). Geometry TS mirrors Python:
  `p' = (cx,cy) + lam * R(phi) * (p - template.centroid)`, angle `wrap(template.angle_deg + phi_deg)`,
  area `template.area_px2 * lam^2`.
- Python API: binds `127.0.0.1` only; stdlib HTTP server (no extra framework); UTF-8 JSON; errors
  `{ "error": "...", "detail": "..." }` with 4xx/5xx. When `LUMBARLABEL_API_TOKEN` is set, every
  `/api/*` request except `/api/health` requires `X-LumbarLabel-Token` or `?token=` (constant-time
  check, 401 on failure). CORS reflects only loopback/Tauri origins.
- Tauri shell: window controls only (custom titlebar); generates a random per-launch token and
  chooses a free loopback port, spawns the sidecar with `LUMBARLABEL_API_TOKEN`, exposes
  `get_api_config` to the frontend, forwards logs and kills its sidecar tree on exit (Job Object).
  See [`tauri_setup.md`](tauri_setup.md) for resolution order, build, and packaging.

## Sidecar CLI and static serving

```text
python -m lumbarlabel.api --host 127.0.0.1 --port 8765 --data-root <dir> [--static frontend/dist]
```

With `--static`, the server serves `frontend/dist` and SPA fallback at `/`. Data root defaults to
`LUMBARLABEL_DATA_ROOT`, else `D:/lumber/data/raw` when present. Subjects must reside under the
data root unless `LUMBARLABEL_ALLOW_ANY_PATH=1`. No image files are written; persistence goes
through `Session` / `SubjectStore` under `.anno/`.

## HTTP API contract

All endpoints are under `/api`. When token auth is enabled, send `X-LumbarLabel-Token` (or
`?token=`) except for `/api/health`. `context`, `image`, `measurements/save|confirm|delete`,
`measurements/batch_apply`, `measurements/carry`, `missing`, and `missing/clear` accept optional
`repeat=<id>` for blind repeat copies (uses `Session.open_repeat`; context returns
`active_repeat` and `repeat_ids`). Mutating endpoints return updated `frame_detail` where
applicable.

### GET

| Endpoint | Purpose / key params |
| --- | --- |
| `/api/health` | `{ ok, version, data_root }` |
| `/api/subjects` | Subjects with series summaries and image counts |
| `/api/series?subject=` | Series list (`name`, `kind`, `count`, `first`, `last`) |
| `/api/frames?subject=&series=&offset=&limit=&status=` | Paged frame list + status (`none/partial/draft/confirmed`) |
| `/api/context?subject=&series=&frame=&repeat=` | Image size, status, annotations/missing, templates, frame detail, nearby annotations |
| `/api/image?subject=&series=&frame=&mode=display\|raw&invert=&enhance=&denoise=&temporal_window=&repeat=` | PNG display image or raw bytes (in-memory cache) |
| `/api/template_atlas?subject=&template_version=&template_source=` | Render template atlas image |
| `/api/branches?subject=&series=` | Series action branches |
| `/api/qc?subject=&limit=` | QC issues from `scan_subject_qc` |
| `/api/export?subject=&format=csv\|labelme\|branches\|all` | ZIP download (`Export`/`LabelMe`/branch files) |
| `/api/repeats?subject=&series=&frame=` | Repeat IDs for frame |
| `/api/repeats/compare?subject=&series=&frame=&repeat=` | Frame comparison primary vs repeat |
| `/api/repeats/aggregate?subject=` | Subject repeatability aggregate |
| `/api/history?subject=` | Undo/redo availability and labels for the subject (sidecar session history) |

### POST

| Endpoint | Purpose / body highlights |
| --- | --- |
| `/api/resolve` | Resolve candidate (`cx/cy/lam/phi_deg`, `bbox`, `quad`, or `endplate_points`) to full contour metadata; same semantics as MCP. |
| `/api/measurements/save` | Save measurement (`review_state` default `draft`, `source` default `web`); 409 on confirmed conflict unless `overwrite_confirmed: true`. |
| `/api/measurements/confirm` | Confirm listed `vertebrae` (or all current records) and save. |
| `/api/measurements/delete` | Delete measurement/missing for a vertebra; 409 on confirmed record unless `overwrite_confirmed: true`. |
| `/api/measurements/batch_apply` | Apply/carry next `count` frames with anchor interpolation; skips existing records. |
| `/api/measurements/carry` | Copy missing vertebrae from previous frame as drafts. |
| `/api/missing` | Save/update `MissingRecord` (full or direction-only; `position`/`direction`, `reason`, `note`, `review_state`). |
| `/api/missing/clear` | Clear missing record and restore measured status where applicable. |
| `/api/templates` | Create/update template variant from `contour` + `arc_indices` (`long_arc`, `sign`) on source image. |
| `/api/templates/delete` | Delete template variant by `source_image`. |
| `/api/templates/select` | Activate template variant for subject (`template_version`, `template_source`). |
| `/api/branches` | Create/update branch (`action`, `phase`, `start`, `end`, optional `index`). |
| `/api/branches/delete` | Delete branch by `index`. |
| `/api/repeats/delete` | Delete all files of a blind repeat ID across the subject. |
| `/api/history/undo` / `/api/history/redo` | Restore the previous/next file snapshot for the subject; returns `action` and updated history summary. |

## Conventions and safety

- Reuse core helpers (`Session`, `SubjectStore`, `geometry`, `imaging`, `mcp_ops`); never
  reimplement geometry. Each request uses a short-lived `Session` so external MCP writes are
  visible on the next read.
- Candidate modes are mutually exclusive: standard transform, `bbox` (rotated-template bbox
  least-squares fit; omitted `endplate_angle_deg` defaults `phi_deg=0`), `quad` (order
  superior-anterior, superior-posterior, inferior-posterior, inferior-anterior), or
  `endplate_points` (superior endplate endpoints). Multiple variants require explicit
  `template_version` + `template_source`.
- Confirmed annotations are protected; `overwrite_confirmed: true` is required to overwrite or
  delete them. MCP writes are always `source="llm"` + `review_state="draft"`; only human/Web
  confirm promotes them. Blind mode hides annotations client-side
  (`include_annotations=false`, `show_existing=false` on MCP); the API still returns data to the UI.
- `context` includes a `history` summary (`can_undo/can_redo`, labels). The sidecar keeps up to 30
  undo entries per subject in memory, snapshotting affected frame/template/branch/repeat files
  before and after successful mutations. History is process-local and does not include writes made
  by external MCP clients.
