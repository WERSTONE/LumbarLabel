# Clean10 blind visual annotation report (f0233 + f0150)

- Repo commit: `e726826` (isolated worktree branch `t3/tenth-clean-blind-visual-annotation-test`)
- Clean blind root: `C:/Users/35297/AppData/Local/Temp/lumbar_blind_clean/0001/` (only images + `.anno/templates.json`; frame annotations not read before locking)
- Temp work dir: `C:/Users/35297/AppData/Local/Temp/llm_visual_bench_clean10/`
- Series: `低剂量X线序列` (946x958). Template: v1, source `高剂量X线/R01.jpg`.
- Final f0233 prediction and image were locked **before** opening `D:/lumber/data/raw/0001/.anno/frames/低剂量X线序列__f0233.json`.
  - Locked image: `final_f0233.png`, sha256 `3aaafdc39721b7d0d6005f9a1f5387b67abd8294a2ecf87757655634523596a3`
  - Locked params: `final_f0233_pred.json`
- f0150 was annotated blind without reading any reference; final files saved for subjective assessment.

## Workflow actually used

1. Read `get_annotation_guide()` and viewed `render_template_atlas("0001", template_version=1, data_root=...)` (`atlas_v1.png`). Used the S1-anchor / count-up rule and template geometry (anterior left, posterior right).
2. Viewed f0233 with `render_frame(..., temporal_window=8, denoise=False/True, grid=True)` and `render_grid`, plus temporal-average / CLAHE / DoG bone-map inspection images.
3. Level verification with `render_landmarks` (f0233: `landmarks_f0233.png` and `landmarks_f0233.json`; f0150: `landmarks_f0150.png`). Proposed centers for S1, L5..L1 and a T12 candidate above L1, then re-rendered after correcting the chain.
4. Per-vertebra endpoint picking with `render_vertebra(..., focus_endplate=True, grid_step=10, zoom=4, temporal_window=8, denoise=True, show_existing=False)`; submitted candidate mode D `endplate_points` for the superior endplate using template v1 / `高剂量X线/R01.jpg`.
5. Only after locking f0233 did I read the reference JSON, then computed metrics (reference edge_score uses raw single-frame gray; verified by recomputing reference edge_score on raw f0233 and matching the JSON to 5 decimals; the clean-root raw frame is byte-identical to the raw-root frame).

## f0233 predicted vs reference

Reference note: `S1` is explicitly marked `missing` (`reason: blurred`), while L1–L5 are present. Our blind run did submit an S1 candidate but it is not scored (no reference contour).

| Vertebra | Pred cx,cy | Ref cx,cy | Centroid err px | Pred angle | Ref angle | Abs angle err | Pred λ | Ref λ | λ rel err | IoU | Edge pred / ref |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| L1 | 315.1, 352.8 | 365.0, 378.9 | **56.3** | 28.6° | 36.3° | 7.7° | 0.352 | 0.335 | +4.8% | **0.112** | 0.0614 / 0.0618 |
| L2 | 295.1, 444.8 | 307.8, 450.3 | 13.9 | 20.2° | 27.7° | 7.5° | 0.346 | 0.353 | -2.0% | 0.655 | 0.0518 / 0.0697 |
| L3 | 282.1, 534.9 | 262.6, 535.8 | 19.5 | 24.7° | 18.6° | 6.1° | 0.351 | 0.351 | 0.0% | 0.550 | 0.0718 / 0.0626 |
| L4 | 264.8, 627.8 | 240.4, 625.4 | 24.6 | 6.3° | 2.2° | 4.1° | 0.349 | 0.353 | -0.9% | 0.510 | 0.0618 / 0.0629 |
| L5 | 252.5, 722.0 | 250.8, 731.1 | 9.3 | -13.8° | -14.8° | 1.0° | 0.349 | 0.363 | -3.8% | 0.752 | 0.0721 / 0.0731 |
| **L1–L5 mean** | | | **24.7** | | | **5.3°** | | | **|mean| 2.3%** | **0.516** | **0.0640 / 0.0658** |
| **L2–L5 mean** | | | **16.8** | | | **4.7°** | | | **|mean| 1.7%** | **0.617** | **0.0644 / 0.0671** |

Locked f0233 endplate pairs: L1 `[[298,305],[370,339]]`, L2 `[[270,400],[350,422]]`, L3 `[[261,488],[338,521]]`, L4 `[[227,593],[312,598]]`, L5 `[[203,699],[287,676]]`, S1 (not scored) `[[216.5,799.0],[289.7,760.0]]`.

### Summary of errors

- **Level misalignment: no off-by-one level substitution.** Every L1–L5 prediction corresponds to its true reference level. In particular, L2–L5 vertical placements are close: y errors are L2 5.5 px, L3 0.9 px, L4 2.4 px, L5 9.1 px. The S1 anchor correctly kept L5 adjacent to S1 and excluded T12/ribs.
- The error is dominated by **horizontal (x) placement and endplate slope**, not level order:
  - x errors: L1 -49.9 px, L2 -12.7 px, L3 +19.5 px, L4 +24.4 px, L5 +1.7 px.
  - L1 is by far the worst: 56.3 px centroid error, 7.7° angle error, IoU 0.112. Our L1 contour was centered roughly half a vertebral body too far anterior/left/up (contour span ~x255–372 vs reference L1 ~x314–419). **L1 was not improved and is not usable.**
  - L5 is the best (9.3 px, 1.0°, IoU 0.752). L2/L3/L4 are partially usable (IoU 0.51–0.66) but shifted/rotated.
- Overall f0233 L1–L5: 24.7 px mean centroid error, 5.3° mean absolute angle error, 2.3% mean absolute λ error, mean IoU 0.516, edge_score 0.064 vs reference 0.066.
- **Comparison to clean7 / clean9:** clean7 was 19.8 px / IoU 0.57; clean10 is worse on both (24.7 px / 0.516), driven entirely by L1 (excluding L1: 16.8 px / 0.617, roughly comparable/slightly better than clean7). Clean9 post-hoc diagnosis reported IoU 0.81 for the endplate tool under the correct level; clean10 did **not** reproduce that (mean IoU 0.516, L2–L5 0.617, only L5 0.752). The endplate two-point tool was accurate for scale (λ errors ≤4.8%, mean 2.3%) but its accuracy was limited by the manually clicked endpoints (slope error 4–8° at L1–L4) and the resulting centroid offset, not by the chord→λ/φ conversion itself. At L1 the endpoint pair midpoint was far left of the true endplate chord, and the tool's template-centroid-offset conversion amplified that into a ~50 px x error.
- **Did level verification help?** Yes for hierarchy safety (correct L1–L5 ordering and S1 anchor, no off-by-one), but **no for anatomical precision**. `render_landmarks` only showed point markers/labels; it confirmed order but did not show a centerline/contour overlay or detect that my assumed straight spine axis systematically missed the curved column (L1 is much more to the right in the reference). It also did not force checking that each landmark sits inside the actual cortical body. A blind annotator can pass the order check while still placing L1/L2/L3/L4 off-center.

## f0150 blind annotation (no reference)

Final files:
- `final_f0150.png`, sha256 `ec8740b40f372ffc977222118d87423e385dbbc5054a4af3b39ebf3005848e6e` (full frame, grid, t8, denoise, candidate overlay)
- `final_f0150_zoom.png` (crop `[340,150,610,800]`, zoom 2, grid, contours/endplates)
- `final_f0150_pred.json` (input endplate pairs + resolved transforms)
- Verification overlay on enhanced bone map: `f0150_overlay_black.png`

Blind f0150 predicted parameters (endplate_points mode, template v1):

| Vertebra | cx, cy | angle | λ | φ | Submitted superior-endplate endpoints |
|---|---:|---:|---:|---:|---|
| L1 | 487.0, 258.0 | 12.98° | 0.340 | 3.00° | (458.6, 218.0), (534.5, 230.9) |
| L2 | 481.0, 330.0 | 15.20° | 0.350 | 4.01° | (451.8, 287.1), (534.4, 302.2) |
| L3 | 473.0, 410.0 | 9.96° | 0.350 | 2.96° | (440.8, 370.1), (523.4, 382.4) |
| L4 | 462.0, 500.0 | 3.39° | 0.350 | 4.97° | (422.4, 467.1), (507.7, 467.8) |
| L5 | 452.0, 600.0 | -7.35° | 0.350 | 14.00° | (405.3, 571.4), (491.6, 558.0) |

Subjective assessment (no reference read): f0150 is substantially cleaner than f0233 and the L1–L5 chain is visually continuous and ordered from the S1/sacrum region upward. The contours enclose the bright vertebral bodies; superior endplate lines follow the dark disc/endplate borders and progress from +13° at L1 to −7° at L5, consistent with the lordotic curve. L1/L2 overlap slightly at the L1–L2 disc due to template height, and the upper endplates still have a few pixels of uncertainty from low-dose blur; L3–L5 fit looks good. S1 was used only for level anchoring and was not submitted (no reference for this case).

## Remaining tool / process problems

1. **`render_landmarks` verifies order, not anatomy.** It needs contour/template overlay or a projected vertebral-body outline, and ideally a suggested center/axis, so annotators can see that level k sits on the actual body rather than merely in the right vertical order.
2. **Manual endpoint clicking is the dominant error source** on low-dose upper lumbar levels. The two-point mode converts endpoints to λ/φ/centroid consistently, and λ came out accurate (mean 2.3%), but a few pixels of slope error produce 4–8° angle errors, and shifting the chord midpoint shifts the centroid substantially through the template centroid offset (especially L1, ~50 px). A residual/edge-fit refinement or snapping to the local endplate ridge would reduce this.
3. **`focus_endplate` view is hard to inspect in the lower lumbar / upper lumbar extremes** because the crop is small and the candidate contour/endplate colors can be similar; a wider context inset and/or paired inverted/enhanced view would help. I used a custom contrast/DoG inspection image only in temp.
4. **`edge_score` is not discriminative** here (pred 0.064 vs ref 0.066 despite IoU 0.11–0.75); it cannot be used to judge level/anatomical correctness and should be reported alongside (not instead of) contour overlap and centroid/angle errors.
5. **Temporal averaging (t8) reduces noise but blurs thin endplates**; using both t0 and t8 side-by-side was useful, but the final endpoint decision still benefited from manual contrast enhancement. The pipeline does not expose a single "best of t0/t8/denoise" selection aid.
6. **S1 reference was missing/blurred** in f0233, so the very structure used for anchoring had no scored contour; the picked S1 had to be treated as an anchor only. The blind process cannot tell whether S1 itself is correct.
7. My process error: I approximated the spine centerline as a straight line; the reference actually has a stronger curve (L1 centroid at x≈365, L4 at x≈240). I did not weigh the automated seed/chain proposal enough as a cross-check for horizontal drift. Level order was verified but center placement was not.

## Temp files and paths

All temp outputs are under `C:/Users/35297/AppData/Local/Temp/llm_visual_bench_clean10/` (clean subject root untouched):
- Helpers: `run_ops.py`, `enhance.py`, `crop_grid.py`, `clahe_crop.py`, `adversarial_view.py`, `lower_view.py`, `overlay_check.py`
- f0233: `final_f0233.png` (sha256 `3aaafdc...96a3`), `final_f0233_zoom.png`, `final_f0233_pred.json`, `cands_v1.json`, `cands_v2.json`, `cands_v3.json`, `landmarks_f0233.png`, `landmarks_f0233.json`, `final_ep_L1..S1.png`, `overlay_v1/v2/v3*.png`, inspection PNGs/JSONs
- f0150: `final_f0150.png` (sha256 `ec8740b...8e6e`), `final_f0150_zoom.png`, `final_f0150_pred.json`, `f0150_cands_ep.json`, `f0150_resolved.json`, `f0150_overlay_black.png`, `landmarks_f0150.png/json`, `f0150_vert_L1..L5.png/json`, inspection PNGs
- Reference read after lock: `D:/lumber/data/raw/0001/.anno/frames/低剂量X线序列__f0233.json`

No source files were modified. Only this report is added under `scripts/`.
