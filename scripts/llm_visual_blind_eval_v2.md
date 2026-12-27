# Round-2 blind visual-annotation evaluation (v2 MCP tooling)

## Scope, protocol and blind-condition disclosure

- Subject/frame: `0001/低剂量X线序列/f0233.jpg` (946×958), plus `f0150.jpg` (different posture, no reference annotation present).
- Templates: all predictions use `template_version=1`, `template_source=高剂量X线/R01.jpg` (including L3, whose active default is v3).
- Predictions were written to `%TEMP%/llm_visual_bench_v2/f0233_predictions_locked.json` (content SHA-256 `10f338746023212c1fa6c93c1668debf882acd6fcad0babd8dc082a4414f44a0`) **before** opening `低剂量X线序列__f0233.json`.
- **Blind-condition violation by the tool (important):** `render_vertebra(..., show_existing=False)` still returned the full `existing` annotation in its response metadata and still printed `existing=confirmed source=template area=6338 angle=+18.6deg` in the workspace header. This happened on the first L3 workspace test. I therefore *accidentally saw* L3's existing centroid/lam/area/angle before locking. I did not open the reference JSON until after the lock, and predictions for L1/L2/L4/L5 were not read from the reference, but **the L3 result in this report cannot be treated as a blind result** and the overall v2 numbers are tainted accordingly. The leak must be fixed before any further blind evaluation.
- Work files and all renders are under `%TEMP%/llm_visual_bench_v2/`; no `.anno` or source images were modified. No source code was changed. Only this report file is committed.
- Extra local preprocessing (OpenCV Gaussian/NLM/CLAHE/median, written to temp only) was used to see the low-dose spine on f0233 because the tool has no stronger denoise option; final candidates and overlays were produced and checked with the v2 MCP functions.

## f0233: locked prediction vs reference

| Vertebra | pred cx,cy | ref cx,cy | pred θ | ref θ | pred λ | ref λ | centroid err (px) | |angle| err (°) | λ err (%) | IoU |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| L1 | 328.0, 355.0 | 365.0, 378.9 | 19.99 | 36.35 | 0.3400 | 0.3354 | 44.07 | 16.35 | 1.35 | 0.228 |
| L2 | 305.0, 447.0 | 307.8, 450.3 | 22.00 | 27.73 | 0.3700 | 0.3527 | 4.32 | 5.72 | 4.91 | 0.834 |
| L3 | 262.0, 537.0 | 262.6, 535.8 | 18.00 | 18.59 | 0.3500 | 0.3509 | 1.30 | 0.58 | 0.25 | 0.954 |
| L4 | 243.0, 640.0 | 240.4, 625.4 | 12.00 | 2.19 | 0.3400 | 0.3527 | 14.87 | 9.82 | 3.60 | 0.629 |
| L5 | 219.0, 738.0 | 250.8, 731.1 | 10.00 | -14.81 | 0.3300 | 0.3628 | 32.49 | 24.81 | 9.04 | 0.384 |

Summary (v2, 5 vertebrae):

- Centroid error: **mean 19.41 px**, **max 44.07 px** (L1).
- Absolute angle error: **mean 11.46°**, max 24.81° (L5).
- λ error: **mean 3.83%**, max 9.04% (L5).
- Contour IoU: **mean 0.606**, min 0.228 (L1).
- `edge_score` (recomputed on raw gray with `guidance.edge_score`, reproducing reference stored values): reference mean **0.0660**, candidate mean **0.0705**. Candidate scores are higher on L1/L3/L4 despite L1 IoU 0.228.

## Comparison with round-1 baseline

Round-1 baseline (`scripts/llm_visual_blind_eval.md`): centroid mean 28.47 / max 46.50 px; |angle| mean 15.26°; λ mean 5.29%; IoU mean 0.438.

| Metric | Round 1 | Round 2 (all 5) | Round 2 excluding leak-tainted L3 |
|---|---:|---:|---:|
| Centroid mean / max (px) | 28.47 / 46.50 | **19.41 / 44.07** | 23.94 / 44.07 |
| Absolute angle mean (°) | 15.26 | **11.46** | 14.18 |
| λ error mean (%) | 5.29 | **3.83** | 4.73 |
| IoU mean | 0.438 | **0.606** | 0.519 |

Per-vertebra improvements/regressions vs round 1:

- **L1 — major regression:** centroid 11.37 → 44.07 px and IoU 0.643 → 0.228, although λ and angle improved. My visual/edge-score chain placed L1 too far left and too flat (ref 365,379, θ=36.3°).
- **L2 — clear improvement:** centroid 29.06 → 4.32 px, angle 15.73° → 5.72°, IoU 0.418 → 0.834; λ slightly worse (3.6% → 4.9%).
- **L3 — improvement but NOT blind:** 38.64 → 1.30 px, angle 6.59° → 0.58°, IoU 0.325 → 0.954, due to accidental metadata/header leak.
- **L4 — mixed:** centroid 16.81 → 14.87 px, IoU 0.572 → 0.629, λ ~same, angle slightly worse (7.81° → 9.82°).
- **L5 — better centroid/IoU/λ but angle worse:** centroid 46.50 → 32.49 px, IoU 0.232 → 0.384, λ 11.8% → 9.0%, but |angle| 22.81° → 24.81° (missed the strong lordotic L5 tilt, θ=−14.8°).

So v2 has a modest real improvement outside the tainted L3, concentrated at L2/L5, but the L1 shift was a regression; the headline 5-level improvement is inflated by the leak.

## Iterations, tool calls and image inspection

- f0233: two main placement generations, each refined with edge-score grid searches and visual overlay checks: (1) initial wrong chain around x≈475→360/y≈315→595 (posterior to the bodies); (2) corrected chain around x≈330→220/y≈355→738 after stronger local smoothing and reference-resolution inspection; then a final quantized pass and lock. Approximately 2–3 substantive refinement rounds (plus many display/polarity/crop attempts).
- f0150: one pass of edge-score search plus overlay check; locked once; no reference exists (`frame_status=none` for f0150).
- Generated ~186 PNGs in `%TEMP%/llm_visual_bench_v2` (most are exploratory polarity/enhance/crop/smoothing variants); inspected roughly 70–80 images visually. About 30–35 tool/API call batches (Python scripts invoking MCP functions) plus ~12 local CV preprocessing scripts.
- Most time-consuming step: locating the spine chain and leveling it on noisy f0233 (distinguishing vertebral bodies from posterior elements/foramina and finding the lordotic L5 curve). f0150 was substantially easier.

## f0150 (no GT, different posture)

No annotation exists in `.anno/frames` for f0150 (`frame_status=none`), so only a blind prediction/overlay was produced (locked JSON `f0150_predictions_locked.json`, overlay `f0150_final_overlay.png`).

| Vertebra | cx | cy | θ (global) | λ |
|---|---:|---:|---:|---:|
| L1 | 445 | 333 | +4° | 0.35 |
| L2 | 447 | 415 | +2° | 0.35 |
| L3 | 447 | 505 | -1° | 0.34 |
| L4 | 439 | 594 | -5° | 0.34 |
| L5 | 431 | 690 | -10° | 0.34 |

Qualitative: the enhanced inverted render of f0150 was clearly easier to read than f0233; vertebral bodies, dark disc gaps and posterior foramen ovals were visible. The overlay boxes sit on the body column with disc gaps between them. Residual uncertainty remains ±10 px in position and ±5–8° in endplate angle; no quantitative check is possible because no GT was found.

## Remaining limitations / tool UX observations

1. **Critical blind leak:** `render_vertebra(show_existing=False)` exposes `existing` in returned metadata and in header text (`existing=confirmed source=... area=... angle=...`). It must strip existing fields/header when `show_existing=False`. (Also `frame_status`/`missing` reveal annotation state; handled less severely.)
2. **`edge_score` is not a usable acceptance check:** candidates can score above the reference on raw edge_score (mean 0.0705 vs 0.0660; L1 pred 0.0644 vs ref 0.0619 with IoU 0.228) and edge-score maximization on smoothed images actively pulled some centers toward wrong edges. It is not exposed per candidate by `render_frame`/`render_vertebra` metadata either; I had to recompute it locally. The guide still has no acceptance checklist/threshold.
3. **No built-in denoise / display recipe for low-dose:** default auto-polarity gave inverted=true; on f0233 it was hard to separate body/disc/foramina from noise even at zoom 3, and I needed local Gaussian/NLM smoothing to find the column. `render_vertebra` zoom=3 magnifies grain; a smoothed/bilateral display option or side-by-side raw/smoothed view would help.
4. **Candidate labels/overlay clutter:** default candidate label text covers endplates/contours; setting `label=''` worked as a workaround but is undocumented. A `show_labels=false`/legend-only option is needed.
5. **Template metadata / phi semantics:** mandatory explicit version/source for L3 worked and the error is clear. `phi_deg` is still relative to each template's base angle (L4 base −1.58°, L5 base −21.35°), so global angles vary widely for similar phi; `render_vertebra` shows both but `render_frame` labels show only lam/phi. Showing global angle in the per-candidate label would reduce misinterpretation.
6. **Output/UX friction:** Windows console default encoding garbled Chinese unless `PYTHONIOENCODING=utf-8`; `list_templates()` returns a very long JSON that is easily truncated in console (printing a compact summary is needed); `render_frame` candidate metadata lacks `area_px2`/`edge_score`; `render_vertebra` with `show_existing=False` still leaks as above.
7. **f0150 has no GT** in `.anno/frames`; if it is intended as a second blind check, a reference annotation or explicit rubric is needed.

## Residual error sources

- L1 was mis-centered by ~44 px and under-rotated by 16°: the upper lumbar spine bends right in this posture, while my visual chain was extrapolated too straight/left; edge-score optimization on the smoothed image reinforced that wrong local edge.
- L5 was ~32 px left and 25° wrong: I assumed a mild monotonic decrease in endplate angle and missed the strong lordotic negative tilt (−14.8°).
- λ values are relatively good (≤9%); centroid/angle remain the main error sources on noisy low-dose frames.
- L3's near-perfect error is not evidence of blind skill because of the tool leak; excluding it, v2 is only slightly better than round 1 overall and has one large regression (L1).
