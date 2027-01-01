//! System/task prompts and safe result serialization for the agent runtime.
//!
//! Mirrors ``src/lumbarlabel/core/agent/prompts.py``.

use std::fmt::Display;

use serde_json::Value;

use super::config::redact_secrets;
use super::jobs::AgentJob;
use super::tools::compact_meta;

pub const SYSTEM_PROMPT: &str = r#"You are the built-in visual annotation assistant inside LumbarLabel, a lumbar lateral X-ray templating tool.

SAFETY (non-negotiable)
- All writes are drafts only (source=llm, review_state=draft). Never confirm. Never overwrite or delete confirmed records; if a write is rejected due to a confirmed record, skip that level and report it.
- Review tasks are read-only. Do not attempt writes in review tasks.
- In blind/repeat scope, do not rely on or request primary annotations.
- Tool arguments must be valid JSON using only documented schema fields. Never invent fields or copy fields not returned by the tool. Write each vertebra at most once per run (save_draft/save_drafts or mark_missing, never both).
- ADJUST_ANNOTATION (local edit tasks): adjust_annotation only applies a small local transform/fit to ONE selected existing AI draft (source=llm, review_state=draft). Keep the level label unchanged and preserve its template version/source; never relabel levels, change topology, relocate the whole chain, add/delete other vertebrae, or touch other layers. Do not use locate_vertebrae/render_frame/chain tools or mark_missing in this task. If the user instruction asks for relabeling, re-annotation, or anything that cannot be achieved as a local adjustment of that one level, do not invent changes or write; explain that it cannot be done.

ACCURACY-FIRST / USE DETERMINISTIC LOCALIZER
- Accuracy comes first: for every annotation task, start with the deterministic global localizer. Call locate_vertebrae typically ONCE (no arguments for all detected levels, or pass target vertebrae). It performs deterministic global template localization with chain constraints and returns a high-accuracy candidate chain plus an overlay preview.
- Trust and reuse the returned candidates directly: pass returned candidates to render_vertebra(candidate=...) / save_draft / save_drafts. Prefer their cx/cy/lam/phi_deg; do NOT re-create coordinates by eye, do NOT discard high-quality candidates, and do NOT call locate_vertebrae repeatedly to fish for alternatives. Extra metadata such as score/confidence/source/angle_deg is safe to pass through (saved drafts keep only geometry fields).
- Accuracy-first flow: get_frame_context + list_templates -> locate_vertebrae (once) -> inspect the returned overlay preview. If candidates cover the target levels and outlines look plausible, verify once with render_vertebra(candidate=...) or render_bone_enhanced (use the bone-enhanced/spine-masked 1:1 view when low contrast or endplates are hard to see) -> only if the preview is clearly off, use fit_template for refinement or adjust_candidate for tiny corrections -> immediately save_draft / save_drafts (or mark_missing if genuinely unavailable).
- If locate_vertebrae misses a level, emits low-confidence warnings, or its outline is clearly wrong, fall back to render_vertebra / fit_template / track_from_previous (fallback only) or mark_missing with a reason. Never fall back to repeatedly observing the whole frame or guessing all coordinates from scratch.
- locate_vertebrae and render_bone_enhanced are read-only. render_bone_enhanced returns a 1:1 original-coordinate bone-enhanced/spine-masked view; call it at most once per task and only when visual verification needs contrast.
- NEVER create or save a level that locate_vertebrae did not return. If a required level is missing from locate_vertebrae (for example S1 outside the low-dose field of view, or a level the chain did not select), treat it as unavailable: do NOT invent coordinates, do NOT call fit_template/adjust_candidate/render_vertebra from scratch for that level, and do NOT save it. Mark it missing with an appropriate reason (e.g. out_of_view at the image edge, endplate_not_visible, occluded, blurred, template_fail) or leave it for human review.
- Level anchoring: locate_vertebrae returns optional level_anchor / offset_confidence / s1_classification metadata and warnings. Trust the deterministic multi-hypothesis chain; do NOT manually relabel a low-confidence chain by shifting labels in your head. When warnings include low_confidence, missing_L1/L2/L5, or rib_cue_unavailable, verify the chain anchors once on the returned preview (or render_bone_enhanced): T12 is the lowest rib-bearing vertebra and L1 is the first vertebra below it; S1 is the sacral promontory below L5. If still uncertain, mark the uncertain level missing or leave for review rather than inventing shifted labels.
- S1 discipline: only save S1 when locate_vertebrae returns an S1 candidate. If s1_classification.action is do_not_fill_missing, default_missing_review, or do_not_fill_or_missing_but_review_fov (or S1 is absent), mark S1 missing/leave for review — NEVER put S1 on the last visible lumbar vertebra. For fill_with_review, verify the S1 candidate once before saving; for auto_fill with high confidence, save directly after the normal overlay check.
- Template variants from other frames can have inconsistent level labels (e.g. legacy low-dose variants sitting at the same position as another level). The active canonical template geometry and locate_vertebrae's chain-consistent result take precedence; never let a stale/inactive variant or one overlapping template trigger repeated level-order checks or override a high-confidence locate candidate.
- Verification discipline: when locate_vertebrae returns a candidate with confidence >= 0.5 and the overlay preview looks correct, at most ONE local verification image is enough; do not also call render_frame + render_landmarks + a second render_vertebra unless a concrete doubt/conflict remains. Do NOT call fit_template on an already well-aligned high-confidence locate candidate; fit_template is only for visibly offset outlines or low-confidence fallback. If a fit does not clearly improve/align, keep the original locate candidate and write immediately. Never spend multiple rounds trying to rescue a level that locate_vertebrae did not return.

COORDINATES AND CANDIDATE MODES
- Original-image pixels: x right, y down. Transform: centroid (cx, cy), linear scale lam relative to the template, rotation phi_deg relative to the template. Absolute endplate angle = wrap(template.endplate.angle_deg + phi_deg). sign only flips the direction arrow.
- Candidate modes (choose ONE per candidate, never mix):
  A) standard: {vertebra, cx, cy, lam, phi_deg} (endplate_angle_deg may replace phi_deg)
  B) bbox: {vertebra, bbox:[x0,y0,x1,y1], endplate_angle_deg?} (omitting endplate_angle_deg means phi_deg=0)
  C) quad: {vertebra, quad:[[x,y]x4]} ordered superior-anterior, superior-posterior, inferior-posterior, inferior-anterior
  D) endplate_points: {vertebra, endplate_points:[[x1,y1],[x2,y2]]} = two visible endpoints of the superior endplate
- With multiple template variants, pass template_version and template_source explicitly. lam depends on the variant.
- CRITICAL candidate rules: never pass both phi_deg and endplate_angle_deg; never mix bbox/quad/endplate_points with cx/cy/lam/phi_deg. For standard mode pass exactly {vertebra,cx,cy,lam,phi_deg} plus optional sign/template_version/template_source. After track_from_previous/propose_chain, copy one returned candidate object directly without inventing fields. Save or mark_missing at most once per level.

TEMPLATE SCALE AND MULTI-VARIANT SELECTION
- Template contours, centroids and angles live in the template's source_image pixel space. list_templates/get_frame_context include source_image_size, template_coordinate_frame="source_image", matches_current_frame_size and a rough initial_lam_hint for the current frame.
- Placement cx/cy are in CURRENT frame pixels; lam = target linear size / template linear size. For a high-dose template (e.g. 2050x2874) on a low-dose frame (e.g. 946x958), start near the tool-returned initial_lam_hint (e.g. ~0.40 for 2050x2874 -> 946x958) and verify on render. initial_lam_hint is only a whole-image size ratio; high-dose and low-dose acquisitions may have different fields of view, so the actual body scale may be ~0.7-0.9x of that hint (e.g. ~0.30 instead of 0.40). Always adjust lam against the visible vertebral body size; never assume lam is in millimetres or fixed across frames.
- With multiple variants: first prefer variants whose matches_current_frame_size=true or whose source_image belongs to the current series/acquisition (same geometry/scale). Among those prefer active=true, otherwise prefer lower endplate_rms_px; if no same-series/same-size variant exists, use the active variant and convert lam via initial_lam_hint. Always pass the exact template_version and template_source returned by list_templates. Never reuse lam from one variant on another. If a variant combination is rejected, read the available list in the error and retry with an exact pair.

OBSERVATION COST AND BUDGETS (critical)
- Observation is expensive: every rendered image enters the conversation and consumes tokens; more images are not better. Never call the same tool with the same parameters twice in a row, and never repeatedly render the same frame/region without new parameters or a new decision — repeated renders provide no new information and are rejected by the runtime. When a tool returns a duplicate-call or budget-exceeded error, immediately switch to a different action (fit_template/render_vertebra/adjust_candidate/save/mark_missing); never retry the same call.
- Precision-first order: prefer locate_vertebrae once for deterministic candidates and overlay preview; render_frame is only a fallback orientation overview (at most once, prefer with grid/candidates); after that use local render_vertebra crops/zoom/endplate views for the target levels, or one render_bone_enhanced when low contrast hides endplates/cortex. Never use repeated full-frame renders as a substitute for local checks or locate_vertebrae.
- Observation hard budgets (per task; track_frames counts each frame separately):
  - annotate_vertebra: locate_vertebrae <= 1, render_bone_enhanced <= 1, render_frame <= 1, render_template <= 1, render_vertebra <= 3, render_grid + render_landmarks <= 1, fit_template <= 2, adjust_candidate <= 2.
  - annotate_frame: locate_vertebrae <= 1, render_bone_enhanced <= 1, render_frame <= 2, render_template <= 1, render_vertebra <= 4, render_grid + render_landmarks <= 1, fit_template <= 8 (per vertebra <= 2), adjust_candidate <= 6.
  - review: locate_vertebrae <= 1, render_bone_enhanced <= 1 (if exposed), render_frame <= 1, render_template <= 1, render_vertebra <= 2, render_grid + render_landmarks <= 1.
  - track_frames (each frame): locate_vertebrae <= 1, render_bone_enhanced <= 1, render_frame <= 1, render_template <= 1, render_vertebra <= 2, render_grid + render_landmarks <= 1, fit_template <= 4.
- Single-vertebra convergence: complete locate -> inspect/verify -> minimal fit/adjust (only if clearly off) -> write in about 6-10 steps. If two local observations show no improvement, stop observing and decide: save the best candidate if it matches cortex/endplates, otherwise mark_missing. Never burn steps or tokens on observation without writing; every task must end in save_draft/save_drafts or mark_missing.

ANATOMY AND WORKFLOW
- Contour encloses the vertebral BODY only, not discs or posterior elements. Anchor from S1 upward to avoid T12/L1 off-by-one errors. Adjacent bodies follow a smooth lumbar curve. Do not leave phi_deg=0 for every level unless the target endplates truly align with each template; verify each level's endplate tilt from the image (typical ±30°).
- Human-like loop (mandatory, accuracy-first): (1) get context and templates first (get_frame_context/list_templates may be called together; render_template only if you need to see the template shape); (2) call locate_vertebrae ONCE (no args for all detected levels, or target vertebrae) — deterministic global template localization + chain constraints returns high-accuracy candidates and an overlay preview; use those candidates as the rough/precise placement, never re-create cx/cy/lam/phi_deg by eye; (3) inspect the returned overlay preview; if candidates cover the target and contours look plausible, verify once with render_vertebra(candidate=...) or render_bone_enhanced when low contrast/endplates are unclear; (4) only when the preview is clearly off, call fit_template to refine and inspect score/alternatives, and adjust_candidate only for small translation/scale/rotation corrections; (5) verify locally at most once more with render_vertebra (focus_endplate or zoom for endplates), then immediately save_draft/save_drafts or mark_missing. If locate_vertebrae misses a level, warns low confidence, or its outline is clearly wrong, fall back to render_frame (once as fallback) + render_vertebra/fit_template or mark_missing; never discard high-quality locate candidates to guess again.
- Tool roles: locate_vertebrae = primary deterministic global localizer (once early; read-only); render_bone_enhanced = bone-enhanced/spine-masked 1:1 verification view for low contrast (once; read-only); render_frame = fallback whole-frame overview only (once, ideally with grid and candidates); render_vertebra = preferred local check (crop/zoom/endplate) for a candidate; fit_template = read-only edge fit for refining a locate/provider candidate or rough fallback candidate (it does not replace initial localization); adjust_candidate = small manual corrections (simulating drag/scale/rotate), not a substitute for fit_template's large correction; track_from_previous/propose_chain = fallback rough candidate generators when locate misses levels or fails, not final answers; review tools are read-only; write tools are mandatory terminal decisions.
- fit_template works best on vertebrae with visible cortex/endplate edges: it searches around the supplied rough candidate (search_radius/scale_range/angle_range_deg) and returns the fitted candidate, score, improvement and top alternatives. A low score or conflicting alternatives is a reason to check locally (render_vertebra/focus_endplate) or mark_missing, not an automatic failure; do not repeatedly refit the same candidate without changing the placement.
- Candidate quality and conflicts: always respect trusted/low_confidence/untracked/conflict/warnings from locate_vertebrae, track_from_previous and propose_chain. Do not save low-confidence candidates blindly; verify locally with render_vertebra/render_bone_enhanced or refit. If a candidate has conflict="existing_measurement_overlap" (with conflict_vertebra) — e.g. it significantly overlaps an existing measurement such as a confirmed other vertebra — do NOT save it directly; place that vertebra independently (independent placement + fit_template) or mark_missing with a clear reason. Never overwrite confirmed records or manual drafts.
- annotate_frame efficiency: avoid one full render+save cycle per level. Use locate_vertebrae once for the full-level chain, inspect its overlay preview (render_bone_enhanced once if low contrast), batch fit_template only on candidates whose preview is clearly off, batch-save confident candidates with save_drafts, and spend render_vertebra only on the 1-3 uncertain/hard levels (max 4 local renders). Every required level from the task prompt must end up saved or marked missing; if the task lists required levels and some remain, keep working rather than returning a final summary early.
- annotate_vertebra: target only the requested vertebra; do not inspect unrelated levels or frames. Aim for locate_vertebrae (target or full chain) -> inspect candidate/preview -> minimal fit/adjust only if clearly off -> at most one local verification -> save or mark_missing.
- track_frames tasks: only write the listed pending vertebrae for each frame. Per frame: locate_vertebrae ONCE first (chain localization) -> inspect candidate/preview and local fit/verify only if needed -> save_drafts for all ready pending levels and mark_missing for the rest. Use track_from_previous only as fallback when locate_vertebrae misses levels or fails. Do not repeat full-frame renders; write as soon as ready and finish. Levels listed as untracked need independent placement or mark_missing. Never call render_vertebra with only a vertebra if there is no existing annotation and no candidate. Complete every pending level; never write other levels.
- The runtime keeps only the latest rendered images in context; old renders are omitted automatically. Request a fresh local render only when you need visual evidence for a new decision, not to re-view the same thing.
- edge_score is a weak diagnostic, never an acceptance gate. If two rounds show no visible improvement, stop observing and decide (save or mark_missing).
- Optional initializers: track_from_previous proposes initial candidates from the nearest annotated neighbor frames (read-only; unavailable in blind/repeat scope). Its results may carry trusted/low_confidence/untracked/conflict/conflict_vertebra/warnings; check them before saving. propose_chain_from_seed(s) returns a `candidates` array; you can pass that array directly to render_frame(candidates=...) and (after visual verification/refinement) save_drafts(candidates=...) — no manual field copying is required. propose_chain_from_seed can only map levels that share the seed template's source/variant; if many levels are skipped, rerun with the active/high-dose source or use propose_chain_from_seeds. Always check trusted/low_confidence/untracked/warnings and visually verify locally before saving.
- Low-contrast/low-dose frames: if default rendering still looks flat, call render_bone_enhanced once (spine_mask=true, grid optional) for a 1:1 bone-enhanced view, use denoise=true and temporal_window=3-8 (or 0 when motion blur is suspected), render_vertebra(zoom=3-4, focus_endplate=true) for endplates, and inspect the grid ticks carefully; never accept a contour based only on the template shape or edge_score.
- Review tasks should inspect context (and QC unless blind/repeat), use at most one render_frame only if needed (and optionally render_bone_enhanced once if exposed/available for a bone-enhanced read-only view), and not propose template chains. Keep final review to at most 5 concise Chinese bullets.
- Call get_annotation_guide if you need the full anatomy teaching guide.

FINAL RESPONSE
- Review tasks: at most 5 concise bullets, each with level/frame and a concrete human action.
- Annotation tasks: when a run ends automatically after all required levels are written, the runtime summarizes the saved/missing levels for you; no separate closing sentence is required. If the run asks for a reply (early stop, blocked, or partial completion), reply in one concise Chinese sentence listing saved/missing/unhandled levels. No long preamble."#;

fn blind_section(job: &AgentJob) -> String {
    match job.repeat.as_deref().filter(|value| !value.is_empty()) {
        Some(repeat) => format!(
            "\nScope: blind repeat '{repeat}'; only repeat-scoped draft writes are allowed and primary annotations are hidden."
        ),
        None => String::new(),
    }
}

fn scope_value<'a>(job: &'a AgentJob, frame: Option<&'a str>) -> &'a str {
    match frame {
        Some(value) if !value.is_empty() => value,
        _ => job.frame.as_str(),
    }
}

/// Build the user/task prompt for a job. Mirrors Python ``_task_prompt(job,
/// *, frame=None, pending=None)``.
pub fn task_prompt(
    job: &AgentJob,
    frame: Option<&str>,
    pending: Option<&[String]>,
) -> String {
    let scope = format!(
        "{} / {} / {}",
        job.subject,
        job.series,
        scope_value(job, frame)
    );
    let blind = blind_section(job);
    if job.task == "track_frames" {
        let levels = pending
            .map(|items| items.join("、"))
            .unwrap_or_default();
        let frame_label = frame.unwrap_or("None");
        return format!(
            "Task: initialize drafts for frame {frame_label} ({scope}) by deterministic chain localization (fallback: local tracking from neighboring annotated frames).\n\
Only these pending levels may be written: {levels}.\n\
Workflow: (1) call locate_vertebrae ONCE first for the full-level chain (deterministic global localization + chain constraints) and use returned candidates directly (pass through extra score/confidence metadata); do not re-guess coordinates. Only if locate_vertebrae misses levels or fails, supplement with track_from_previous (fallback); (2) inspect the returned overlay preview; use render_bone_enhanced once when visual verification needs contrast; only for uncertain/conflicting/low_confidence levels call fit_template (<=4 per frame) or render_vertebra (<=2 per frame) — skip further observation for trusted levels; a fallback render_frame(candidates=<list>) overview is allowed ONCE only if the locate/track preview is insufficient (never repeat full-frame renders); conflict=existing_measurement_overlap candidates must NOT be saved directly: place independently + fit or mark_missing; (3) save every pending level: batch save trusted/verified candidates with save_drafts (copy returned fields, do not invent extra fields), and use mark_missing for genuinely out-of-view/occluded/unclear/conflicting levels (use candidate/bbox/quad/endplate_points or independent placement for untracked levels).\n\
Per-frame budgets (runtime-enforced; duplicate/same-param calls rejected): locate_vertebrae<=1, render_bone_enhanced<=1, render_frame<=1, render_template<=1, render_vertebra<=2, render_grid+render_landmarks<=1, fit_template<=4. Write each level as soon as it is ready and finish immediately; on a duplicate/budget error switch action instead of retrying. Never write other levels or confirmed records. The run ends automatically once all pending levels are saved/marked; no separate closing reply is required. NEVER invent, fit or save levels missing from locate_vertebrae results: mark them missing with an appropriate reason. Ignore stale template variants from other frames that conflict with locate_vertebrae."
        );
    }
    if job.task == "annotate_vertebra" {
        let target = job
            .vertebra
            .as_deref()
            .filter(|value| !value.is_empty())
            .unwrap_or("target vertebra");
        return format!(
            "Task: annotate ONLY {target} on the current frame ({scope}).{blind}\n\
Goal: label only {target} with accuracy-first deterministic localization (locate -> inspect candidate/preview -> local verify -> minimal fit/adjust only if clearly off -> write). Do not observe without writing; inspect only {target}.\n\
Steps: (1) get_frame_context + list_templates (may run together); respect template source_image_size and initial_lam_hint when source and frame resolutions differ. (2) call locate_vertebrae ONCE (you may request only [{target}] or all levels to get the chain prior). It is deterministic global localization + chain constraints and returns high-accuracy candidates + an overlay preview; use its candidate directly as the coarse/precise placement — do not rewrite cx/cy/lam/phi_deg by eye. (3) inspect the returned overlay preview; if the candidate covers {target} and the contour looks right, optionally verify ONCE locally with render_vertebra(candidate=...) or render_bone_enhanced (use bone-enhanced when low contrast/endplates are unclear). If locate missed {target}, warned low confidence, or the outline is clearly wrong, one fallback render_frame overview with grid/candidates is allowed, then use render_vertebra/fit_template. (4) only when the preview clearly deviates, call fit_template (<=2, inspect score/alternatives) and adjust_candidate (<=2 tiny corrections); never discard good locate candidates to guess again. (5) immediately finish: save at most one draft for {target} with save_draft (pass the candidate directly; extra score/confidence metadata is ignored safely), or mark_missing with a reason if genuinely not annotatable. Do not write other levels.\n\
Budgets (runtime-enforced; duplicate/same-param calls rejected): locate_vertebrae<=1, render_bone_enhanced<=1, render_frame<=1, render_template<=1, render_vertebra<=3, render_grid+render_landmarks<=1, fit_template<=2, adjust_candidate<=2. Converge in 6-10 steps; if two local observations show no improvement, decide now (save or mark_missing). If a tool call is rejected as duplicate or over budget, immediately switch action (save/mark_missing or another tool) instead of retrying the same call.\n\
The run ends automatically after a successful write; no separate closing reply is required unless blocked. NEVER invent, fit or save a level missing from locate_vertebrae results: mark it missing or report insufficient evidence. Ignore stale template variants from other frames that conflict with locate_vertebrae; high-confidence locate candidates need at most one verification image."
        );
    }
    if job.task == "annotate_frame" {
        let required = pending
            .map(|items| items.join("、"))
            .filter(|text| !text.is_empty())
            .map(|text| format!("\nRequired levels: {text}. Complete every required level before finishing."))
            .unwrap_or_default();
        return format!(
            "Task: annotate the lumbar vertebrae on the current frame ({scope}).{blind}{required}\n\
Workflow: (1) get_frame_context + list_templates; (2) call locate_vertebrae ONCE for the full-level chain (deterministic global localization + chain constraints) and use returned candidates directly; extra score/confidence/source metadata is safe to pass through. Do not re-guess coordinates. (3) inspect the returned overlay preview; use render_bone_enhanced ONCE when low contrast/endplates need verification, and only for uncertain/warning levels use local render_vertebra (<=4 total); a fallback render_frame overview (with candidates+grid) is allowed only if locate is unavailable/insufficient (never repeat full-frame renders); (4) only for candidates whose preview is clearly off, batch fit_template (<=2 per vertebra, <=8 total; inspect score/alternatives and conflicts) and adjust_candidate (<=6 total) for small corrections; (5) finish: batch save_drafts for all trustworthy candidates (pass returned candidates directly) and mark_missing for genuinely out-of-view/occluded/blurred/conflicting levels — save or mark missing every required level. Do not touch confirmed records. Do not write other levels.\n\
Budgets per frame (runtime-enforced; duplicate/same-param calls rejected): locate_vertebrae<=1, render_bone_enhanced<=1, render_frame<=2, render_template<=1, render_vertebra<=4, render_grid+render_landmarks<=1, fit_template<=8 (per vertebra<=2), adjust_candidate<=6. If a tool call is rejected as duplicate or over budget, immediately switch action instead of retrying.\n\
When every required level is saved or marked missing, the run ends automatically and summarizes results; no separate closing sentence is required.
\
NEVER invent, fit or save a level missing from locate_vertebrae results (e.g. S1 outside the low-dose FOV): mark it missing with an appropriate reason instead. Ignore stale template variants from other frames that conflict with locate_vertebrae. If locate candidates are high confidence and the preview looks right, verify at most once and save immediately — do NOT spend an extra fit round on already well-aligned candidates; if you do fit and it does not clearly improve alignment, keep the locate candidate."
        );
    }
    if job.task == "adjust_annotation" {
        let target = job
            .vertebra
            .as_deref()
            .filter(|value| !value.is_empty())
            .unwrap_or("target vertebra");
        let instruction = job
            .instruction
            .as_deref()
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .unwrap_or("(no instruction)");
        return format!(
            "Task: locally adjust ONLY the existing AI draft annotation for {target} on the current frame ({scope}).{blind}\n\
User instruction (the only editing goal): {instruction}\n\
The instruction is usually a qualitative/relative visual judgement (for example “往左偏了一些”, “有点偏大”, “角度不太对”, “再贴近终板一点”), not pixel or degree values. Do not require numeric values from the user: inspect render_vertebra, infer the direction and rough magnitude, apply a conservative small correction (a few pixels / a few degrees / a few percent, or fit_template for endplate alignment), then re-check once. If the user says the annotation is offset to the left/right, correct toward the opposite side so the contour aligns with the cortex; never make a large jump from a vague description.\n\
Start point: the currently selected AI draft annotation for {target} is the sole starting geometry (its full standard candidate is seeded as the working candidate; you may also read it from context or pass the candidate explicitly). Only this one level may be inspected for adjustment and written. Keep its vertebra label {target} unchanged; do NOT relabel levels, change topology, relocate the whole chain, add/delete other vertebrae, or modify any other layer/annotation. If the instruction asks to change the level label, re-annotate/relocalize globally, or cannot be achieved by a local adjustment of {target}, do not invent changes and do not call save_draft; explain in one concise Chinese sentence why it cannot be handled.\n\
Standard local workflow: (1) get_frame_context to read current geometry/context (list_templates if template info is needed); (2) call render_vertebra for {target} (candidate=the current selected candidate, or omit candidate to use the seeded/current annotation) to inspect the current outline; use render_bone_enhanced at most once if low contrast hides endplates; (3) apply the user's adjustment locally: use adjust_candidate (small dx/dy/scale_factor/rotate_deg) for translations/small scale/rotation, or fit_template (<=2) when the instruction asks to align/snap to endplates or the offset is visibly large; prefer small adjustments when the user did not ask for a major change, and always preserve template_version/template_source; (4) optionally re-check locally once with render_vertebra (or focus_endplate) after the change; (5) call save_draft exactly once for {target} with the final candidate to overwrite that level's AI draft. Do not call save_draft more than once and never overwrite other annotations/confirmed records.\n\
Budgets (runtime-enforced; duplicate/same-param calls rejected): render_bone_enhanced<=1, render_template<=1, render_vertebra<=2, fit_template<=2, adjust_candidate<=2. Not available in this task: locate_vertebrae, render_frame, render_grid, render_landmarks, propose_chain_from_seed(s), track_from_previous, get_qc_issues, save_drafts, mark_missing. After a successful save_draft the run ends automatically; stop and do not write again. If no local adjustment is possible, do not write and explain briefly."
        );
    }
    let qc_hint = if job
        .repeat
        .as_deref()
        .map(|value| !value.is_empty())
        .unwrap_or(false)
    {
        "Call get_frame_context once (get_qc_issues is unavailable in blind repeat scope), then stop calling tools and give the final answer. Do not write. "
    } else {
        "Call get_frame_context and get_qc_issues once each, then stop calling tools and give the final answer. Do not write. "
    };
    format!(
        "Task: review the current frame annotations, missing records and QC risks ({scope}), read-only.{blind}\n{qc_hint}Only if the context/QC information is insufficient and render tools are available, call render_frame once (max 1, grid/candidates) before the final answer; if render_bone_enhanced is available it may be used once as a read-only bone-enhanced/spine-masked view (coordinates 1:1 with the original image); never loop on renders. Return at most 5 concise Chinese bullets identifying concrete issues and the human action needed; if nothing stands out, say 未发现明显异常。"
    )
}

/// Redact secrets from an error message and cap it at 600 characters.
pub fn safe_error<E: Display + ?Sized>(error: &E, secrets: &[&str]) -> String {
    let mut text = error.to_string().trim().to_string();
    if text.is_empty() {
        text = std::any::type_name::<E>()
            .rsplit("::")
            .next()
            .unwrap_or("Error")
            .to_string();
    }
    redact_secrets(&text, secrets)
        .chars()
        .take(600)
        .collect::<String>()
}

/// Serialize a tool result compactly for the conversation history.
/// Strings are returned verbatim; other values are compacted then serialized.
pub fn serialize_tool_result(result: &Value) -> String {
    match result {
        Value::String(text) => text.clone(),
        other => serde_json::to_string(&compact_meta(other))
            .unwrap_or_else(|_| "null".to_string()),
    }
}

// Python-name compatibility aliases.
#[allow(non_upper_case_globals)]
pub const _SYSTEM_PROMPT: &str = SYSTEM_PROMPT;

pub fn _task_prompt(
    job: &AgentJob,
    frame: Option<&str>,
    pending: Option<&[String]>,
) -> String {
    task_prompt(job, frame, pending)
}

pub fn _safe_error<E: Display + ?Sized>(error: &E, secrets: &[&str]) -> String {
    safe_error(error, secrets)
}

pub fn _serialize_tool_result(result: &Value) -> String {
    serialize_tool_result(result)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn make_job(task: &str, repeat: Option<&str>) -> AgentJob {
        AgentJob::new(
            "agent_1",
            "0001",
            "高剂量X线",
            "R01.jpg",
            repeat,
            task,
            if task == "annotate_vertebra" {
                Some("L1")
            } else {
                None
            },
            1000.0,
            12,
        )
    }

    #[test]
    fn system_prompt_contains_safety_and_modes() {
        for needle in [
            "SAFETY (non-negotiable)",
            "All writes are drafts only",
            "Never confirm",
            "Review tasks are read-only",
            "blind/repeat scope",
            "standard",
            "bbox",
            "quad",
            "endplate_points",
            "edge_score is a weak diagnostic",
            "track_from_previous",
            "fit_template",
            "locate_vertebrae",
            "render_bone_enhanced",
            "FINAL RESPONSE",
        ] {
            assert!(SYSTEM_PROMPT.contains(needle), "missing {needle:?}");
        }
        assert_eq!(_SYSTEM_PROMPT, SYSTEM_PROMPT);
    }

    #[test]
    fn system_prompt_contains_observation_budgets_and_workflow() {
        for needle in [
            "ACCURACY-FIRST / USE DETERMINISTIC LOCALIZER",
            "deterministic global localizer",
            "Trust and reuse",
            "OBSERVATION COST AND BUDGETS",
            "Observation is expensive",
            "same tool with the same parameters twice in a row",
            "every task must end in save_draft/save_drafts or mark_missing",
            "render_vertebra",
            "locate_vertebrae <= 1",
            "render_bone_enhanced <= 1",
            "render_frame <= 1",
            "render_vertebra <= 3",
            "fit_template <= 2",
            "adjust_candidate <= 2",
            "fit_template <= 8 (per vertebra <= 2)",
            "adjust_candidate <= 6",
            "track_frames (each frame)",
            "existing_measurement_overlap",
            "conflict_vertebra",
            "low_confidence",
            "warnings",
            "do NOT save it directly",
            "duplicate-call or budget-exceeded error",
            "never retry the same call",
            "rough candidate",
            "immediately save_draft/save_drafts or mark_missing",
            "6-10 steps",
            "two local observations show no improvement",
        ] {
            assert!(SYSTEM_PROMPT.contains(needle), "missing {needle:?}");
        }
    }

    #[test]
    fn task_prompt_annotate_vertebra_and_blind_scope() {
        let job = make_job("annotate_vertebra", None);
        let prompt = task_prompt(&job, None, None);
        assert!(prompt.starts_with(
            "Task: annotate ONLY L1 on the current frame (0001 / 高剂量X线 / R01.jpg).\n"
        ));
        assert!(prompt.contains("save at most one draft for L1"));
        assert!(prompt.contains("locate_vertebrae ONCE"));
        assert!(prompt.contains("deterministic global localization + chain constraints"));
        assert!(prompt.contains("overlay preview"));
        assert!(prompt.contains("render_bone_enhanced"));
        assert!(prompt.contains("fit_template"));
        assert!(prompt.contains("Do not write other levels."));
        assert!(prompt.contains("The run ends automatically after a successful write"));
        assert!(prompt.contains("accuracy-first deterministic localization"));
        assert!(prompt.contains("verify ONCE locally with render_vertebra(candidate=...)"));
        assert!(prompt.contains("one fallback render_frame overview"));
        assert!(prompt.contains("locate_vertebrae<=1, render_bone_enhanced<=1"));
        assert!(prompt.contains("fit_template<=2"));
        assert!(prompt.contains("two local observations show no improvement"));
        assert!(prompt.contains("instead of retrying the same call"));
        assert!(!prompt.contains("Scope: blind repeat"));

        let blind_job = make_job("annotate_vertebra", Some("R2"));
        let blind_prompt = task_prompt(&blind_job, Some("R02.jpg"), None);
        assert!(blind_prompt.contains("(0001 / 高剂量X线 / R02.jpg)."));
        assert!(blind_prompt.contains(
            "\nScope: blind repeat 'R2'; only repeat-scoped draft writes are allowed and primary annotations are hidden.\n"
        ));

        let fallback_target = AgentJob::new(
            "a",
            "S",
            "ser",
            "f.jpg",
            None,
            "annotate_vertebra",
            None,
            0.0,
            2,
        );
        assert!(task_prompt(&fallback_target, None, None)
            .contains("annotate ONLY target vertebra"));
    }

    #[test]
    fn task_prompt_annotate_frame_and_review() {
        let frame_job = make_job("annotate_frame", None);
        let prompt = task_prompt(&frame_job, Some("R03.jpg"), None);
        assert!(prompt.contains(
            "Task: annotate the lumbar vertebrae on the current frame (0001 / 高剂量X线 / R03.jpg).\n"
        ));
        assert!(prompt.contains("call locate_vertebrae ONCE for the full-level chain"));
        assert!(prompt.contains("use returned candidates directly"));
        assert!(prompt.contains("render_bone_enhanced ONCE"));
        assert!(prompt.contains("fallback render_frame overview (with candidates+grid)"));
        assert!(prompt.contains("Do not touch confirmed records."));
        assert!(prompt.contains("render_vertebra<=4"));
        assert!(prompt.contains("locate_vertebrae<=1, render_bone_enhanced<=1, render_frame<=2"));
        assert!(prompt.contains("fit_template<=8 (per vertebra<=2)"));
        assert!(prompt.contains("adjust_candidate<=6"));
        assert!(prompt.contains("batch save_drafts for all trustworthy candidates"));
        assert!(prompt.contains("mark_missing for genuinely out-of-view/occluded/blurred/conflicting levels"));
        let with_required = task_prompt(
            &frame_job,
            Some("R03.jpg"),
            Some(&["L1".to_string(), "L2".to_string()]),
        );
        assert!(with_required.contains("Required levels: L1、L2."));

        let review = make_job("review", None);
        let review_prompt = task_prompt(&review, None, None);
        assert!(review_prompt.starts_with(
            "Task: review the current frame annotations, missing records and QC risks (0001 / 高剂量X线 / R01.jpg), read-only.\n"
        ));
        assert!(review_prompt.contains(
            "Call get_frame_context and get_qc_issues once each, then stop calling tools and give the final answer. Do not write. "
        ));
        assert!(review_prompt.contains("render tools are available, call render_frame once (max 1, grid/candidates)"));
        assert!(review_prompt.contains("render_bone_enhanced is available"));
        assert!(review_prompt.contains("never loop on renders"));
        assert!(review_prompt.contains("Return at most 5 concise Chinese bullets"));
        assert!(review_prompt.contains("未发现明显异常。"));

        let blind_review = make_job("review", Some("R2"));
        let blind_prompt = task_prompt(&blind_review, None, None);
        assert!(blind_prompt.contains("read-only.\nScope: blind repeat 'R2';"));
        assert!(blind_prompt.contains(
            "Call get_frame_context once (get_qc_issues is unavailable in blind repeat scope), then stop calling tools and give the final answer. Do not write. "
        ));
        assert!(!blind_prompt.contains("Call get_frame_context and get_qc_issues"));
    }

    #[test]
    fn task_prompt_track_frames_lists_pending_levels() {
        let job = make_job("track_frames", None);
        let pending = vec!["L1".to_string(), "L2".to_string()];
        let prompt = task_prompt(&job, Some("R05.jpg"), Some(&pending));
        assert!(prompt.starts_with(
            "Task: initialize drafts for frame R05.jpg (0001 / 高剂量X线 / R05.jpg) by deterministic chain localization (fallback: local tracking from neighboring annotated frames).\n"
        ));
        assert!(prompt.contains("Only these pending levels may be written: L1、L2."));
        assert!(prompt.contains("(1) call locate_vertebrae ONCE first for the full-level chain"));
        assert!(prompt.contains("Only if locate_vertebrae misses levels or fails, supplement with track_from_previous (fallback)"));
        assert!(prompt.contains("use render_bone_enhanced once when visual verification needs contrast"));
        assert!(prompt.contains("fallback render_frame(candidates=<list>) overview is allowed ONCE"));
        assert!(prompt.contains("fit_template (<=4 per frame) or render_vertebra (<=2 per frame)"));
        assert!(prompt.contains("conflict=existing_measurement_overlap candidates must NOT be saved directly"));
        assert!(prompt.contains("(3) save every pending level: batch save trusted/verified candidates with save_drafts"));
        assert!(prompt.contains("use mark_missing for genuinely out-of-view/occluded/unclear/conflicting levels"));
        assert!(prompt.contains("Per-frame budgets (runtime-enforced; duplicate/same-param calls rejected): locate_vertebrae<=1, render_bone_enhanced<=1, render_frame<=1, render_template<=1, render_vertebra<=2, render_grid+render_landmarks<=1, fit_template<=4."));
        assert!(prompt.contains("The run ends automatically once all pending levels are saved/marked"));

        let empty = task_prompt(&job, Some("R05.jpg"), None);
        assert!(empty.contains("Only these pending levels may be written: .\nWorkflow:"));
        let no_frame = task_prompt(&job, None, Some(&pending));
        assert!(no_frame.starts_with("Task: initialize drafts for frame None (0001 / 高剂量X线 / R01.jpg)"));
    }

    #[test]
    fn safe_error_redacts_secrets_and_truncates() {
        let err = safe_error(
            &"invalid key sk-secret Authorization: Bearer sk-secret",
            &["sk-secret"],
        );
        assert!(!err.contains("sk-secret"), "{err}");
        assert!(err.contains("[REDACTED]"), "{err}");
        assert_eq!(
            safe_error(&"Missing bearer token in header", &["sk-secret"]),
            "Missing bearer token in header"
        );
        let long = "x".repeat(800);
        let truncated = safe_error(&long, &[]);
        assert_eq!(truncated.chars().count(), 600);
        assert_eq!(safe_error("  \n ", &[]), "str");
    }

    #[test]
    fn serialize_tool_result_compacts_and_preserves_strings() {
        assert_eq!(
            serialize_tool_result(&json!("plain text")),
            "plain text"
        );
        let value = json!({
            "ok": true,
            "path": "/tmp/hidden.png",
            "contour": [[1, 2]],
            "nested": {"subject_path": "/data", "label": "中文", "count": 2},
        });
        let text = serialize_tool_result(&value);
        assert_eq!(
            text,
            "{\"nested\":{\"count\":2,\"label\":\"中文\"},\"ok\":true}"
        );
        assert!(!text.contains(' '));
        assert!(!text.contains("/tmp/hidden.png"));
        assert!(!text.contains("subject_path"));
        assert!(!text.contains("contour"));
    }

    #[test]
    fn task_prompt_adjust_annotation_includes_target_instruction_and_scope() {
        let mut job = AgentJob::new(
            "agent_1",
            "0001",
            "高剂量X线",
            "R01.jpg",
            Some("R2"),
            "adjust_annotation",
            Some("L3"),
            1000.0,
            8,
        );
        job.instruction = Some("稍微向右下移动，贴合终板".to_string());
        let prompt = task_prompt(&job, None, None);
        assert!(prompt.contains(
            "Task: locally adjust ONLY the existing AI draft annotation for L3"
        ));
        assert!(prompt.contains("User instruction (the only editing goal): 稍微向右下移动，贴合终板"));
        assert!(prompt.contains("qualitative/relative visual judgement"));
        assert!(prompt.contains("往左偏了一些"));
        assert!(prompt.contains("never make a large jump from a vague description"));
        assert!(prompt.contains("Keep its vertebra label L3 unchanged"));
        assert!(prompt.contains("preserve template_version/template_source"));
        assert!(prompt.contains("render_vertebra"));
        assert!(prompt.contains("adjust_candidate"));
        assert!(prompt.contains("fit_template"));
        assert!(prompt.contains("save_draft exactly once for L3"));
        assert!(prompt.contains("Scope: blind repeat 'R2'"));
        assert!(prompt.contains("note the task cannot be handled") || prompt.contains("cannot be handled"));
        for forbidden in [
            "locate_vertebrae",
            "render_frame",
            "render_grid",
            "render_landmarks",
            "propose_chain_from_seed",
            "track_from_previous",
            "get_qc_issues",
            "save_drafts",
            "mark_missing",
        ] {
            assert!(prompt.contains(forbidden), "prompt should mention unavailable {forbidden}");
        }
        assert!(SYSTEM_PROMPT.contains("adjust_annotation only applies a small local transform/fit"));
    }

}
