# Blind visual-annotation experiment (LLM, low-dose lateral lumbar X-ray)

## Scope and blind protocol

- Frame: `D:/lumber/data/raw/0001/低剂量X线序列/f0233.jpg` (946×958), low-dose series, frame status `confirmed`.
- Templates: `templates.json`, **template_version = 1 for all vertebrae** (for L3 this comes from `template_variants["L3"]`; the default `templates.L3` is v3 and was deliberately not used).
- All renders used `show_existing=False`. No existing annotation/comparison data, `.bak`, or docs screenshots were consulted before predictions were locked.
- Predictions were written to `locked_pred_f0233.json` and the final overlay `final_f0233_overlay.png` was rendered **before** opening `低剂量X线序列__f0233.json`.
- Working files were kept under `%TEMP%/llm_visual_bench/`; no product data or `.anno` files were modified.

## f0233: final blind predictions (original image coordinates, all template_version=1)

| Vertebra | cx | cy | λ | φ (deg) | base template angle | global angle (base+φ) |
|---|---:|---:|---:|---:|---:|---:|
| L1 | 376.15 | 376.70 | 0.350 | 3.019 | 9.981 | 13.00 |
| L2 | 334.94 | 460.68 | 0.340 | 0.805 | 11.195 | 12.00 |
| L3 | 300.40 | 543.88 | 0.340 | 4.999 | 7.001 | 12.00 |
| L4 | 254.92 | 633.75 | 0.340 | 11.581 | -1.581 | 10.00 |
| L5 | 204.66 | 725.06 | 0.320 | 29.354 | -21.354 | 8.00 |

## f0233: reference values (read only after locking)

| Vertebra | cx | cy | λ | φ (deg) | angle_deg | stored edge_score |
|---|---:|---:|---:|---:|---:|---:|
| L1 | 365.00 | 378.94 | 0.33544 | 26.367 | 36.348 | 0.06185 |
| L2 | 307.81 | 450.29 | 0.35273 | 16.531 | 27.726 | 0.06968 |
| L3 | 262.60 | 535.84 | 0.35088 | 11.586 | 18.587 | 0.06265 |
| L4 | 240.35 | 625.37 | 0.35266 | 3.769 | 2.187 | 0.06288 |
| L5 | 250.76 | 731.13 | 0.36282 | 6.545 | -14.809 | 0.07309 |

## f0233: error metrics

Candidate contours were generated with the same v1 template and `geometry.similarity_apply`; IoU was rasterised at 4× supersampling. `edge_score` was recomputed on `imaging.load_gray(f0233.jpg)` and reproduced the stored reference values to 4 decimals.

| Vertebra | centroid error (px) | angle error (pred − ref, deg) | λ error (%) | contour IoU | edge_score ref | edge_score pred |
|---|---:|---:|---:|---:|---:|---:|
| L1 | 11.37 | -23.35 | 4.3 | 0.643 | 0.0618 | 0.0677 |
| L2 | 29.06 | -15.73 | 3.6 | 0.418 | 0.0697 | 0.0644 |
| L3 | 38.64 | -6.59 | 3.1 | 0.325 | 0.0626 | 0.0616 |
| L4 | 16.81 | +7.81 | 3.6 | 0.572 | 0.0629 | 0.0723 |
| L5 | 46.50 | +22.81 | 11.8 | 0.232 | 0.0731 | 0.0678 |

Summary:

- Centroid error: **mean 28.47 px**, **max 46.50 px** (L5).
- Angle error: mean signed -3.01°, **mean absolute 15.26°**, max absolute 23.35° (L1).
- λ error: **mean 5.29%**, max 11.8% (L5).
- Contour IoU: **mean 0.438**, min 0.232 (L5).
- `edge_score`: reference mean 0.0660, candidate mean 0.0668. The candidate scores slightly *higher* on average while IoU is only 0.44; edge_score is not discriminative at this noise level.

## Iterations and per-round corrections

Coordinates for rounds 0–3 were estimated in a +20° rotated copy of the frame (to make the lumbar chain more vertical), then converted back to original coordinates for locking.

1. **Round 0 (initial proposal, `init_orig.json`)**: five centres along an assumed straight diagonal chain at rotated (335,410), (322,505), (310,600), (296,695), (282,790); λ=0.36 for all; same rotated endplate target -8° for all (global angle 12°).
2. **Round 1 (`r2_rot.json`)**: shifted all centres right/down slightly (rotated L1–L5 (342,412)…(296,797)), reduced λ to 0.33–0.35, introduced per-level angle targets (−7, −7, −8, −6, −12° rotated) and followed visible disc bands/foramen shadows in local crops.
3. **Round 2 (`r3_rot.json`)**: shifted right again (L1 344→L2 332→L3 328→L4 316→L5 301), set L4 target −10° and L5 λ=0.32, matched lower dark disc bands.
4. **Round 3 (locked)**: small +3–5 px right shifts to reduce apparent left bias inside the gray body band: rotated (347,416), (337,509), (333,599), (321,699), (305,802), then inverse-transformed to original coordinates. Locked after 3 refinement rounds.

## f0150 blind round (no GT consulted)

A different-pose frame, `低剂量X线序列/f0150.jpg`, was annotated once without reference data.

| Vertebra | cx | cy | λ | φ (deg) | target global angle |
|---|---:|---:|---:|---:|---:|
| L1 | 463 | 320 | 0.33 | -4.981 | 5° |
| L2 | 450 | 412 | 0.33 | -8.195 | 3° |
| L3 | 440 | 502 | 0.33 | -7.001 | 0° |
| L4 | 436 | 594 | 0.33 | -3.419 | -5° |
| L5 | 430 | 690 | 0.32 | 11.354 | -10° |

Subjective assessment: f0150 was easier to read in the *original* enhanced rendering than f0233: vertebral bodies, disc bands and posterior foramen ovals were distinguishable, and the five contours could be aligned with the dark disc gaps. Still, endplate margins are noisy and ±10–20 px / ±5–10° uncertainty remains; no quantitative check was performed.

## Concrete tool / prompt / render limitations observed

- **Display/default view**: `render_frame(show_existing=False)` with `enhance=True, invert=True` on the original frame was far clearer than my ad-hoc rotated/averaged copies. The tool does not suggest a best display recipe for low-dose polarity/noise; I initially worked in rotated synthetic copies (which flattened contrast) and only saw the clearer original display late.
- **Grid density / labels**: `grid_step` 25–50 still gives coarse precision relative to ~10 px targets, while fine grids plus many candidate labels overlap anatomy. Candidate label boxes (`L1 lam=... phi=...`) cover endplate edges (especially L1/L2) and multi-candidate overlays create overlapping text.
- **Crop / zoom / max_size**: `crop_bbox + zoom + max_size` resizes images; reading coordinates relies on small tick labels and manual interpolation. There is no coordinate readout/cursor crosshair or explicit saved scale factor.
- **Param semantics**: `phi_deg` is relative to the template's base angle, not an absolute angle; base angles are not shown in `render_frame` output and had to be read from `templates.json`. L3's default template is v3 while v1 lives in `template_variants`; a wrong version is easy to pick without an explicit version warning.
- **Template scale**: λ is relative to high-dose source templates; no reference bbox/scale guide is rendered. My λ estimates were reasonably close (3–12% error) but centroid/angle were not.
- **Contrast/resolution**: low-dose 946×958 frame is noisy and blurred at endplates; temporal averaging (2–9 nearby frames) did not clearly improve visibility due to pose drift and mixed structures; CLAHE/unsharp amplified grain.
- **Path / environment friction**: rendering preprocessed copies required a synthetic data root plus `LUMBARLABEL_ALLOW_ANY_PATH=1`; `series` must be `low_dose`, not `low`.
- **edge_score**: values cluster around 0.06–0.07 for both good and poor candidates; it did not rank candidates reliably.

## Honest uncertainties

- I could not reliably separate vertebral body boundaries from posterior elements/foramina in f0233; the contour chain drifted right/up in L2–L3 and badly missed the lordotic L5 position (46 px).
- I assumed a nearly constant endplate angle (~10–13° global), missing the strong per-level lordosis trend (reference 36° at L1 down to −15° at L5); this caused the largest angle errors at L1 and L5.
- Visual angle reading from rotated crops was biased by overlapping posterior shadows and disc bands; λ was overestimated in L5.
- The locked f0233 predictions were preserved after locking even though the later enhanced original render looked different; this is an honest indication of low confidence under the blind protocol.

## Suggested tool improvements

1. Add `show_labels=False` / label placement outside the contour (or compact corner legend) so candidate text does not cover endplates.
2. Return template base angle, active version/source, and bbox size in `render_frame` output; warn if requested `template_version` differs from the default.
3. Offer a recommended low-dose display mode (inverted + CLAHE + gentle denoise) or side-by-side raw/enhanced, and optionally an oriented/cropped rendering mode without synthetic data roots.
4. Add precise coordinate aids: crosshair/cursor readout, minor tick labels at 5–10 px, or a JSON dump of rendered grid mapping; keep crop/zoom metadata in the response.
5. Provide a per-candidate edge/alignment diagnostic that is robust and informative at low SNR (e.g. smoothed gradient score, normal-profile contrast, or top-k alternative proposals), since raw edge_score near 0.06–0.07 is not discriminative.
6. Allow direct per-vertebra local contrast optimization and exportable parameter panels so a human/model can adjust cx/cy/λ/φ against an uncluttered local crop.

## Saved artifact paths (all under `C:/Users/35297/AppData/Local/Temp/llm_visual_bench/`)

- f0233 predictions / metrics: `locked_pred_f0233.json`, `metrics_f0233.json`, `init_orig.json`, `r2_rot.json`, `r3_rot.json`
- f0233 final renders: `final_f0233_overlay.png`, `final_f0233_rot.png`
- f0150 blind predictions / renders: `blind_pred_f0150.json`, `final_f0150_overlay.png`, `final_f0150_zoom.png`
- Intermediate inspection images: `f0233_full.png`, `rot_combo.png`, `rot16_combo_soft.png`, `r1_rot.png`, `r2_rot.png`, `r3_rot.png`, `r1c_L*.png`, `r2_L*.png`, `r2s_L*.png`, `r3_L*.png`, `r3_L3_big.png`, `final_f0150_zoom.png`, `f0150_enh_full.png`, `f0150_enh_zoom.png`, `f0150_enh_up.png`, `f0150_enh_low.png`, plus averaged/rotated experiments in the same temp folder.
