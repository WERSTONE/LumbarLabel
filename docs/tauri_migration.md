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
  `{ "error": "...", "detail": "..." }` with 4xx/5xx. CORS currently `*` (token auth pending).
- Tauri shell: window controls only (custom titlebar); spawns sidecar, forwards logs, reuses an
  already-healthy server on 8765, kills its sidecar tree on exit (Job Object). See
  [`tauri_setup.md`](tauri_setup.md) for resolution order, build, and packaging.

## Sidecar CLI and static serving

```text
python -m lumbarlabel.api --host 127.0.0.1 --port 8765 --data-root <dir> [--static frontend/dist]
```

With `--static`, the server serves `frontend/dist` and SPA fallback at `/`. Data root defaults to
`LUMBARLABEL_DATA_ROOT`, else `D:/lumber/data/raw` when present. Subjects must reside under the
data root unless `LUMBARLABEL_ALLOW_ANY_PATH=1`. No image files are written; persistence goes
through `Session` / `SubjectStore` under `.anno/`.

## HTTP API contract

All endpoints are under `/api`. `context`, `image`, `measurements/save|confirm|delete`, `missing`,
and `missing/clear` accept optional `repeat=<id>` for blind repeat copies (uses `Session.open_repeat`;
context returns `active_repeat` and `repeat_ids`). Mutating endpoints return updated `frame_detail`
where applicable.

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

### POST

| Endpoint | Purpose / body highlights |
| --- | --- |
| `/api/resolve` | Resolve candidate (`cx/cy/lam/phi_deg`, `bbox`, `quad`, or `endplate_points`) to full contour metadata; same semantics as MCP. |
| `/api/measurements/save` | Save measurement (`review_state` default `draft`, `source` default `web`); 409 on confirmed conflict unless `overwrite_confirmed: true`. |
| `/api/measurements/confirm` | Confirm listed `vertebrae` (or all current records) and save. |
| `/api/measurements/delete` | Delete measurement/missing for a vertebra. |
| `/api/measurements/batch_apply` | Apply/carry next `count` frames with anchor interpolation; skips existing records. |
| `/api/measurements/carry` | Copy missing vertebrae from previous frame as drafts. |
| `/api/missing` | Save/update `MissingRecord` (full or direction-only; `position`/`direction`, `reason`, `note`, `review_state`). |
| `/api/missing/clear` | Clear missing record and restore measured status where applicable. |
| `/api/templates` | Create/update template variant from `contour` + `arc_indices` (`long_arc`, `sign`) on source image. |
| `/api/templates/delete` | Delete template variant by `source_image`. |
| `/api/templates/select` | Activate template variant for subject (`template_version`, `template_source`). |
| `/api/branches` | Create/update branch (`action`, `phase`, `start`, `end`, optional `index`). |
| `/api/branches/delete` | Delete branch by `index`. |

## Conventions and safety

- Reuse core helpers (`Session`, `SubjectStore`, `geometry`, `imaging`, `mcp_ops`); never
  reimplement geometry. Each request uses a short-lived `Session` so external MCP writes are
  visible on the next read.
- Candidate modes are mutually exclusive: standard transform, `bbox` (rotated-template bbox
  least-squares fit; omitted `endplate_angle_deg` defaults `phi_deg=0`), `quad` (order
  superior-anterior, superior-posterior, inferior-posterior, inferior-anterior), or
  `endplate_points` (superior endplate endpoints). Multiple variants require explicit
  `template_version` + `template_source`.
- Confirmed annotations are protected; `overwrite_confirmed: true` is required to overwrite. MCP
  writes are always `source="llm"` + `review_state="draft"`; only human/Web confirm promotes them.
  Blind mode hides annotations client-side (`include_annotations=false`, `show_existing=false` on
  MCP); the API still returns data to the UI.
