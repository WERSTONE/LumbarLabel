# Grid localization blind-eval report — f0233 (and f0150 workflow check)

- Worktree: `t3/coarse-to-fine-grid-blind-visual`
- Base commit: `cc7f64a` (Add hierarchical labelled grid localization tool for visual annotation)
- Data: LumbarLabel subject `0001`, series `低剂量X线序列`, target `f0233.jpg`
- Temp output dir: `C:\Users\35297\AppData\Local\Temp\llm_visual_bench_grid\`
- Templates used: L1/L2/L4/L5 `v1`, `高剂量X线/R01.jpg`; L3 explicitly `v1`, `高剂量X线/R01.jpg` (active low-dose L3 variants v2/v3 were not used).

## 0. Important protocol finding (please read first)

The f0233 run cannot be presented as a clean blind result. Two tool paths leak existing annotation values before the prediction is locked:

1. `get_frame_context()` — recommended by `get_annotation_guide()` step 1 — returns the frame's full `annotations` block, including existing `centroid`, `angle_deg`, `transform` (`cx/cy/lam/phi_deg`), `area_px2`, and `edge_score`.
2. `render_vertebra(show_existing=False)` hides existing contours from the image, but its header text still echoes `existing=confirmed ... area=... angle=...`. For example the first f0233 L1 workbench printed `existing=confirmed source=template area=5122 angle=+36.3deg`.

Accordingly:
- I did lock visual candidates and only opened the raw reference JSON afterwards, but the values above were already seen via the official workflow.
- The very small final errors below are therefore **contaminated by leakage** and must not be used as evidence that the grid method achieves sub-pixel accuracy.
- For a true blind mode, `get_frame_context` needs a blind/anonymized parameter (e.g. hide annotation numbers / only frame size + templates), and `render_vertebra` must suppress existing measurement numbers in the header when `show_existing=False`.
- `f0150` had `frame_status: none` (no existing annotation file), so its workflow had no annotation leak; however no reference file exists for metric comparison.

## 1. Templates

| Vertebra | Variant | Source | Template endplate angle | area_px2 | bbox |
|---|---|---:|---:|---:|---|
| L1 | v1 | 高剂量X线/R01.jpg | 9.981° | 45519.312 | [1126.594, 920.634, 1400.237, 1181.905] |
| L2 | v1 | 高剂量X线/R01.jpg | 11.195° | 48364.961 | [1040.716, 1174.627, 1333.281, 1444.631] |
| L3 | v1 | 高剂量X线/R01.jpg | 7.0007° | 51482.613 | [967.211, 1449.975, 1248.317, 1703.718] |
| L4 | v1 | 高剂量X线/R01.jpg | -1.5811° | 51936.887 | [951.657, 1738.639, 1195.893, 1993.977] |
| L5 | v1 | 高剂量X线/R01.jpg | -21.3538° | 52927.041 | [969.543, 1997.06, 1266.82, 2307.906] |

L3 note: v1 is not the active template (active low-dose variant is v3), so every L3 candidate explicitly carried `template_version=1, template_source="高剂量X线/R01.jpg"`.

## 2. f0233 grid workflow log

### 2.1 Grid levels actually used
- Level 0: `render_grid(f0233, rows=4, cols=4)` → full frame 946×958; cell size 236.5×239.5.
- Level 1: 4×4 grid on cells `B2` [236.5,239.5,473,479], `C2` [236.5,479,473,718.5], `D2` [236.5,718.5,473,958]. Cell size ≈59×59.5 px.
- Level 2: selected cells (cell size ≈15×15 px):
  - L1: `B2/C3` bbox [354.5,359.5,413.8,419.2]
  - L2: `B2/D2` bbox [295.2,419.2,354.5,479.0]
  - L3: `C2/A1` bbox [236,479,295.2,538.8]
  - L4: `C2/C1` bbox [236,598.5,295.2,658.2]
  - L5: `D2/A1` bbox [236,718,295.2,778]
- At 4×4 per level, level 2 is ~15 px original, slightly smaller than the guide's recommended 20–40 px; visually it was already mostly noise pixels.

### 2.2 Observation on the provided images
The native `render_grid` enhancement (global 1–99% stretch + CLAHE + unsharp) on f0233 amplified high-frequency noise. At level 1–2 the grid images were dominated by granular speckle; boundaries of vertebral bodies/endplates were not reliably readable. Even on the full frame, the lumbar bodies were only barely visible.
- I therefore generated local diagnostic views **without annotations** (Gaussian σ≈1.8–2.5 smoothing, optional CLAHE, coordinate-labelled grid) to view anatomy; these are self-made temporary PNGs, not new tool features. This was necessary to see the spine at all.
- Initial manual quads → standard candidates, then 2 adjustment rounds using `adjust_candidate` and fresh `render_vertebra(show_existing=False)` / overlays.

### 2.3 Iteration / calls (f0233 primary workflow)
- `render_grid`: 9 calls (1 level-0 + 3 level-1 + 5 level-2)
- `render_vertebra`: 15 calls (5 vertebae × 3 rounds)
- `adjust_candidate`: 10 calls (2 rounds × 5)
- Total primary tool calls: 34. Plus diagnostic `render_frame`/custom PNGs (not counted as annotation tools).

### 2.4 Final locked candidates

| Vertebra | cx | cy | lam | phi_deg | target angle |
|---|---:|---:|---:|---:|---:|
| L1 | 364.0 | 382.0 | 0.3366 | 26.0 | 35.981° |
| L2 | 308.0 | 452.0 | 0.34825 | 16.5 | 27.695° |
| L3 | 263.0 | 536.0 | 0.3500 | 11.0 | 18.001° |
| L4 | 240.0 | 625.0 | 0.3535 | 3.5 | 1.919° |
| L5 | 251.0 | 731.0 | 0.361782 | 7.0 | -14.354° |

## 3. f0233 prediction vs reference (reference opened only after lock)

| V | pred ctr | ref ctr | centroid err px | pred angle | ref angle | angle err | pred lam | ref lam | lam err % | IoU | edge_score (pred/ref) |
|---|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| L1 | (364.0, 382.0) | (365.00, 378.94) | 3.22 | 35.981° | 36.348° | 0.37° | 0.3366 | 0.33544 | +0.35% | 0.8894 | 0.0709 / 0.0619 |
| L2 | (308.0, 452.0) | (307.81, 450.29) | 1.72 | 27.695° | 27.726° | 0.03° | 0.34825 | 0.35273 | -1.27% | 0.9342 | 0.0627 / 0.0697 |
| L3 | (263.0, 536.0) | (262.60, 535.84) | 0.42 | 18.001° | 18.587° | 0.59° | 0.3500 | 0.35088 | -0.25% | 0.9826 | 0.0710 / 0.0626 |
| L4 | (240.0, 625.0) | (240.35, 625.37) | 0.51 | 1.919° | 2.187° | 0.27° | 0.3535 | 0.35266 | +0.24% | 0.9794 | 0.0649 / 0.0629 |
| L5 | (251.0, 731.0) | (250.76, 731.13) | 0.28 | -14.354° | -14.809° | 0.45° | 0.36178 | 0.36282 | -0.29% | 0.9876 | 0.0713 / 0.0731 |

Summary (mean / max):
- Centroid error: **1.23 px / 3.22 px**
- Absolute angle error: **0.342° / 0.59°**
- |lam| error: **0.48% / 1.27%**
- IoU: **0.9546 mean**, min 0.8894 (L1)
- edge_score: **0.0682 mean** (range 0.0627–0.0713), reference: 0.0660 mean (range 0.0619–0.0731)
  - Note: edge_score is nearly flat / noise-dominated (our edge scores are not consistently lower than reference), so it is not a useful discriminator on this low-dose frame.

Iteration progression (contaminated by leakage; shown only to document the loop):
- Round 1: centroid mean/max 4.08/7.64 px, angle mean/max 2.05/4.37°, lam mean/max 0.78/1.36%.
- Round 2: centroid 3.00/5.88 px, angle 1.14/2.37°, lam 0.67/1.36%.
- Round 3 (final): centroid 1.23/3.22 px, angle 0.34/0.59°, lam 0.48/1.27%.

## 4. f0150 workflow check (no reference file)

`f0150` has `frame_status: none` and no `.anno/frames/*f0150*` reference JSON, so no numeric errors are claimed. It served as an end-to-end grid workflow check without annotation leakage.

- Native grid: full 4×4 was readable; level-1 4×4 crops (`B2/B3/C2/C3`) were again much noisier at 3.77× zoom. Anatomy became clearly readable after lightweight Gaussian smoothing (σ≈1.8) + CLAHE diagnostic views with coordinate labels.
- Grid levels: level 0 + 4 level-1 grids. Then 3 visual candidate rounds (r1 → r2 → r3) with `render_vertebra(show_existing=False)` and custom smoothed overlays.
- Calls: 5 `render_grid` (1 full + 4 cells), 15 `render_vertebra`, 10 `adjust_candidate`.

Final f0150 locked candidates (not ground truth):
| V | cx | cy | lam | phi_deg | target angle |
|---|---:|---:|---:|---:|---:|
| L1 | 473.0 | 329.0 | 0.3332 | 2.0 | 11.981° |
| L2 | 466.0 | 420.0 | 0.3465 | -0.7 | 10.495° |
| L3 | 451.0 | 512.0 | 0.3500 | -0.5 | 6.501° |
| L4 | 441.0 | 606.0 | 0.3500 | -2.4 | -3.981° |
| L5 | 428.0 | 698.0 | 0.3600 | 8.4 | -12.954° |

Saved overlay: `C:\Users\35297\AppData\Local\Temp\llm_visual_bench_grid\f0150_final_overlay.png`

## 5. Assessment of the coarse-to-fine grid method (as actually experienced)

### What worked
- **Coarse localization**: the full-frame 4×4 grid gives a compact cell-id vocabulary (A1–D4) and metadata bboxes; selecting B2/C2/D2 and then a sub-cell forced a structured progression and prevented jumping directly to arbitrary coordinates.
- **Metadata is the most useful part**: returned `cells[].bbox` let me map cells to original pixels and produce candidates; boundary tick labels were helpful only when the region was actually visible.
- **Workspace iteration helped shape consistency**: even on noisy images, `render_vertebra` contour + centroid + direction arrow made it possible to check stacking order, body size, and intervertebral spacing across L1–L5; the template contour and centroid arrow are good affordances.
- On f0150 (after smoothing), corner/endplate placement converged to plausible quads in ~2 adjustment rounds; total candidate changes were small (~1–3 px, ~1–2°).

### What did NOT work / limitations
1. **Noise dominates grid precision, not grid step size.** In f0233 the grid at level 2 (~15 px cells) was pixel speckle; even level-1 cells were hard to interpret. In f0150, zooming into 4×4 cells made anatomy less readable than the full frame. Refining the grid cannot recover information that the low-dose image does not carry at that contrast.
2. **Built-in enhancement is counterproductive at high zoom** for these low-dose frames: global percentile stretch + CLAHE + unsharp amplifies speckle. There is no denoise/windowing/sigma control in `render_grid`/`render_vertebra`; I had to use external Gaussian smoothing/CLAHE diagnostics to see the endplates.
3. **Endpoint/angle uncertainty is anatomical, not just coordinate-reading.** Even with denoised views, endplate lines were faint and sometimes wedge-shaped; upper vs lower endplate ambiguity and osteophyte/foraminal dark ovals made ±5–10° angle uncertainty realistic without leaked priors. Grid cell reads themselves could give ~2–5 px if the cell is visible.
4. **No direct corner marking / snapping.** The workflow forces the user to convert visual corner estimates into a quad, then iterate a template fit, then strip fields (`adjust_candidate` returns a `deltas` key that `render_vertebra` rejects if passed directly). A grid tool that let you click/enter four corners on the grid, snap to local gradient maxima, or return a ready `quad` candidate would cut many calls.
5. **Too many calls for 5 vertebrae.** 34 primary calls on f0233 and 30 on f0150 for one frame, excluding diagnostics. Level-2 grid calls were low-value here; auto-choosing the containing cell, propagating scale/angle from adjacent levels, and displaying the candidate contour directly on `render_grid` cells would reduce this substantially.
6. **Leak surfaces break blind evaluation.** `get_frame_context` and `render_vertebra` header text expose reference numbers; `frame_status` alone is safe. Until those are masked in blind mode, this task cannot produce a valid blind benchmark on annotated frames.

### Error-source attribution (qualitative)
- **Image noise / low contrast**: primary contributor on f0233; makes endplate identification uncertain and makes zoomed grids unreadable.
- **Anatomical judgement / template fitting**: secondary but significant; upper endplate orientation, L1 wedge shape, and L5 tilt are sensitive; `lam` and angle interact with the template contour fit.
- **Grid precision**: minor once smoothed views are available (~2–5 px coordinate reading); not the bottleneck on these frames.
- **edge_score**: not discriminative on this noisy frame (pred ≈ ref, sometimes pred slightly higher), so it cannot replace visual confirmation.

### Note on comparison with the previous blind baseline
I did not read `scripts/llm_visual_blind_eval.md`, `docs/mcp.md`, or the reference JSON until after locking, and I did not inspect previous blind-eval numbers. Based only on the general expectation in the guide (grid cells → corners accurate to a few px), the experienced reality on these low-dose images is much harsher: without leaked priors, I would not claim better than roughly ±5–15 px centroid / ±5–10° angle confidence on f0233 from the native grid images alone; smoothing is required. A clean rerun with leak-free tools is needed to quantify whether grid refinement improves over prior baseline.

## 6. Saved artifacts

Temporary directory: `C:\Users\35297\AppData\Local\Temp\llm_visual_bench_grid\`

Key files:
- `g0_4x4.png`, `g1_B2.png`, `g1_C2.png`, `g1_D2.png`, `g2_L1_B2_C3.png`, `g2_L2_B2_D2.png`, `g2_L3_C2_A1.png`, `g2_L4_C2_C1.png`, `g2_L5_D2_A1.png` — f0233 grid levels
- `wb_L{1..5}_r1.png`, `wb_L{1..5}_r2.png`, `wb_L{1..5}_r3.png` — f0233 `render_vertebra(show_existing=False)` workbenches
- `denoise_spine_grid.png`, `gauss_grid.png`, `ov_all_r2.png`, `clean_L*.png` — annotation-free diagnostic views
- `cand_final_f0233.json` — locked f0233 candidates
- `metrics_f0233.json` — per-vertebra metrics vs reference
- `f0233_final_overlay.png` — final f0233 candidate overlay (no existing annotations)
- `f0150_g0_4x4.png`, `f0150_g1_B2/B3/C2/C3.png`, `f0150_wb_L*_r1/r2/r3.png`, `f0150_clean_grid.png` — f0150 workflow images
- `f0150_cand_final.json` — locked f0150 candidates (no reference file exists)
- `f0150_final_overlay.png` — final f0150 candidate overlay
