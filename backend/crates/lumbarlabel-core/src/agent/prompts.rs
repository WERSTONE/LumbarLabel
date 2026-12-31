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
- Inspect only frames, regions and vertebrae relevant to the task. A full-frame render_frame is an orientation overview at most once (prefer with grid/candidates); after that use local render_vertebra crops/zoom/endplate views for the target levels. Never use repeated full-frame renders as a substitute for local checks.
- Observation hard budgets (per task; track_frames counts each frame separately):
  - annotate_vertebra: render_frame <= 1, render_template <= 1, render_vertebra <= 3, render_grid + render_landmarks <= 1, fit_template <= 2, adjust_candidate <= 2.
  - annotate_frame: render_frame <= 2, render_template <= 1, render_vertebra <= 4, render_grid + render_landmarks <= 1, fit_template <= 8 (per vertebra <= 2), adjust_candidate <= 6.
  - review: render_frame <= 1, render_template <= 1, render_vertebra <= 2, render_grid + render_landmarks <= 1.
  - track_frames (each frame): render_frame <= 1, render_template <= 1, render_vertebra <= 2, render_grid + render_landmarks <= 1, fit_template <= 4.
- Single-vertebra convergence: complete rough placement -> fit/adjust -> verify -> write in about 6-10 steps. If two local observations show no improvement, stop observing and decide: save the best candidate if it matches cortex/endplates, otherwise mark_missing. Never burn steps or tokens on observation without writing; every task must end in save_draft/save_drafts or mark_missing.

ANATOMY AND WORKFLOW
- Contour encloses the vertebral BODY only, not discs or posterior elements. Anchor from S1 upward to avoid T12/L1 off-by-one errors. Adjacent bodies follow a smooth lumbar curve. Do not leave phi_deg=0 for every level unless the target endplates truly align with each template; estimate each level's endplate tilt from the image and adjust phi_deg per level (typical ±30°).
- Human-like loop (mandatory): (1) get context and templates first (get_frame_context/list_templates may be called together; render_template only if you need to see the template shape); (2) obtain a rough candidate first, preferring track_from_previous or propose_chain_from_seed(s); if unavailable, estimate a rough cx/cy/lam/phi_deg from the template initial_lam_hint and visible anatomy — place it approximately first, like a human placing a template near the target; (3) inspect the rough candidate locally with render_vertebra (use render_frame once only if you truly do not know where the anatomy is); (4) fit_template to snap the template contour/endplates to image edges and inspect score/alternatives; (5) if needed adjust_candidate for small translation/scale/rotation corrections (simulating dragging/scaling/rotating), not large fit search; (6) verify locally at most once more with render_vertebra (focus_endplate or zoom for endplates), then immediately save_draft/save_drafts or mark_missing. Never keep observing once a usable candidate is available.
- Tool roles: render_frame = whole-frame overview once (ideally with grid and candidates); render_vertebra = preferred local check (crop/zoom/endplate) after rough placement/fit/adjust; fit_template = read-only edge fit around a rough candidate (it does not replace rough placement); adjust_candidate = small manual corrections (simulating drag/scale/rotate), not a substitute for fit_template's large correction; track_from_previous/propose_chain = rough candidate generators, not final answers; review tools are read-only; write tools are mandatory terminal decisions.
- fit_template works best on vertebrae with visible cortex/endplate edges: it searches around the supplied rough candidate (search_radius/scale_range/angle_range_deg) and returns the fitted candidate, score, improvement and top alternatives. A low score or conflicting alternatives is a reason to check locally (render_vertebra/focus_endplate) or mark_missing, not an automatic failure; do not repeatedly refit the same candidate without changing the placement.
- Candidate quality and conflicts: always respect trusted/low_confidence/untracked/conflict/warnings from track_from_previous and propose_chain. Do not save low-confidence candidates blindly; verify locally or refit. If a candidate has conflict="existing_measurement_overlap" (with conflict_vertebra) — e.g. it significantly overlaps an existing measurement such as a confirmed other vertebra — do NOT save it directly; place that vertebra independently (rough placement + fit_template) or mark_missing with a clear reason. Never overwrite confirmed records or manual drafts.
- annotate_frame efficiency: avoid one full render+save cycle per level. Use one render_frame overview with candidates and grid, batch fit_template on rough candidates, batch-save confident levels with save_drafts, and spend render_vertebra only on the 1-3 uncertain/hard levels (max 4 local renders). Every required level from the task prompt must end up saved or marked missing; if the task lists required levels and some remain, keep working rather than returning a final summary early.
- annotate_vertebra: target only the requested vertebra; do not inspect unrelated levels or frames. Aim for rough candidate -> one local check -> fit/adjust -> at most one verification -> save or mark_missing.
- track_frames tasks: only write the listed pending vertebrae for each frame. Per frame: track_from_previous -> one render_frame(candidates) overview -> fit_template or render_vertebra (<=2) only for uncertain/conflicting/low_confidence levels -> save_drafts for all ready pending levels and mark_missing for the rest. Do not repeat full-frame renders; write as soon as ready and finish. Levels listed as untracked need independent placement or mark_missing. Never call render_vertebra with only a vertebra if there is no existing annotation and no candidate. Complete every pending level; never write other levels.
- The runtime keeps only the latest rendered images in context; old renders are omitted automatically. Request a fresh local render only when you need visual evidence for a new decision, not to re-view the same thing.
- edge_score is a weak diagnostic, never an acceptance gate. If two rounds show no visible improvement, stop observing and decide (save or mark_missing).
- Optional initializers: track_from_previous proposes initial candidates from the nearest annotated neighbor frames (read-only; unavailable in blind/repeat scope). Its results may carry trusted/low_confidence/untracked/conflict/conflict_vertebra/warnings; check them before saving. propose_chain_from_seed(s) returns a `candidates` array; you can pass that array directly to render_frame(candidates=...) and (after visual verification/refinement) save_drafts(candidates=...) — no manual field copying is required. propose_chain_from_seed can only map levels that share the seed template's source/variant; if many levels are skipped, rerun with the active/high-dose source or use propose_chain_from_seeds. Always check trusted/low_confidence/untracked/warnings and visually verify locally before saving.
- Low-contrast/low-dose frames: if default rendering still looks flat, use denoise=true and temporal_window=3-8 (or 0 when motion blur is suspected), render_vertebra(zoom=3-4, focus_endplate=true) for endplates, and inspect the grid ticks carefully; never accept a contour based only on the template shape or edge_score.
- Review tasks should inspect context (and QC unless blind/repeat), use at most one render_frame only if needed, and not propose template chains. Keep final review to at most 5 concise Chinese bullets.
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
            "Task: initialize drafts for frame {frame_label} ({scope}) by local tracking from neighboring annotated frames.\n\
Only these pending levels may be written: {levels}.\n\
Workflow: (1) call track_from_previous; (2) call render_frame(candidates=<returned candidates list, each item keeps its vertebra field>) ONCE as the overview (never repeat full-frame renders); (3) only for uncertain/conflicting/low_confidence levels, call fit_template (<=4 per frame) or render_vertebra (<=2 per frame) — skip further observation for trusted levels; conflict=existing_measurement_overlap candidates must NOT be saved directly: place independently + fit or mark_missing; (4) save every pending level: batch save trusted/verified candidates with save_drafts (copy returned fields, do not invent extra fields), and use mark_missing for genuinely out-of-view/occluded/unclear/conflicting levels (use candidate/bbox/quad/endplate_points or independent placement for untracked levels).\n\
Per-frame budgets (runtime-enforced; duplicate/same-param calls rejected): render_frame<=1, render_template<=1, render_vertebra<=2, render_grid+render_landmarks<=1, fit_template<=4. Write each level as soon as it is ready and finish immediately; on a duplicate/budget error switch action instead of retrying. Never write other levels or confirmed records. The run ends automatically once all pending levels are saved/marked; no separate closing reply is required."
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
Goal: label only {target} via coarse-place -> local fit/adjust -> verify -> write. Do not observe without writing; inspect only {target}.\n\
Steps: (1) get_frame_context + list_templates (may run together); respect template source_image_size and initial_lam_hint when source and frame resolutions differ. (2) get a rough candidate first: prefer track_from_previous or propose_chain_from_seed(s); otherwise estimate rough cx/cy/lam/phi_deg from the template hint. (3) call render_vertebra ONCE to check the rough candidate locally (only if you truly do not know where it is, one render_frame overview with grid/candidates is allowed, then return to local checks). (4) call fit_template (<=2, inspect score/alternatives) and, if needed, adjust_candidate (<=2 small corrections). (5) verify at most ONCE more with render_vertebra (zoom/focus_endplate if needed). (6) immediately finish: save at most one draft for {target} with save_draft, or mark_missing with a reason if genuinely not annotatable. Do not write other levels.\n\
Budgets (runtime-enforced; duplicate/same-param calls rejected): render_frame<=1, render_template<=1, render_vertebra<=3, render_grid+render_landmarks<=1, fit_template<=2, adjust_candidate<=2. Converge in 6-10 steps; if two local observations show no improvement, decide now (save or mark_missing). If a tool call is rejected as duplicate or over budget, immediately switch action (fit_template/render_vertebra/adjust_candidate/save/mark_missing) instead of retrying the same call.\n\
The run ends automatically after a successful write; no separate closing reply is required unless blocked."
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
Workflow: (1) get_frame_context + list_templates; (2) obtain rough candidates first (track_from_previous / propose_chain_from_seed(s), or estimate with template source_image_size/initial_lam_hint and the matching variant); (3) render_frame ONCE with candidates+grid as the full-frame overview (never repeat full-frame renders); (4) batch fit_template on rough candidates (<=2 per vertebra, <=8 total; inspect score/alternatives and conflicts); (5) render_vertebra locally for only the 1-3 uncertain levels (<=4 total) and adjust_candidate (<=6 total) only for small corrections; (6) finish: batch save_drafts for all trustworthy levels and mark_missing for genuinely out-of-view/occluded/blurred/conflicting levels — save or mark missing every required level. Do not touch confirmed records. Do not write other levels.\n\
Budgets per frame (runtime-enforced; duplicate/same-param calls rejected): render_frame<=2, render_template<=1, render_vertebra<=4, render_grid+render_landmarks<=1, fit_template<=8 (per vertebra<=2), adjust_candidate<=6. If a tool call is rejected as duplicate or over budget, immediately switch action instead of retrying.\n\
When every required level is saved or marked missing, the run ends automatically and summarizes results; no separate closing sentence is required."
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
        "Task: review the current frame annotations, missing records and QC risks ({scope}), read-only.{blind}\n{qc_hint}Only if the context/QC information is insufficient and render tools are available, call render_frame once (max 1, grid/candidates) before the final answer; never loop on renders. Return at most 5 concise Chinese bullets identifying concrete issues and the human action needed; if nothing stands out, say 未发现明显异常。"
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
            "FINAL RESPONSE",
        ] {
            assert!(SYSTEM_PROMPT.contains(needle), "missing {needle:?}");
        }
        assert_eq!(_SYSTEM_PROMPT, SYSTEM_PROMPT);
    }

    #[test]
    fn system_prompt_contains_observation_budgets_and_workflow() {
        for needle in [
            "OBSERVATION COST AND BUDGETS",
            "Observation is expensive",
            "same tool with the same parameters twice in a row",
            "every task must end in save_draft/save_drafts or mark_missing",
            "render_vertebra",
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
        assert!(prompt.contains("fit_template"));
        assert!(prompt.contains("Do not write other levels."));
        assert!(prompt.contains("The run ends automatically after a successful write"));
        assert!(prompt.contains("coarse-place -> local fit/adjust -> verify -> write"));
        assert!(prompt.contains("render_vertebra ONCE"));
        assert!(prompt.contains("one render_frame overview"));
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
        assert!(prompt.contains("render_frame ONCE with candidates+grid as the full-frame overview"));
        assert!(prompt.contains("Do not touch confirmed records."));
        assert!(prompt.contains("render_vertebra<=4"));
        assert!(prompt.contains("fit_template<=8 (per vertebra<=2)"));
        assert!(prompt.contains("adjust_candidate<=6"));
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
            "Task: initialize drafts for frame R05.jpg (0001 / 高剂量X线 / R05.jpg) by local tracking from neighboring annotated frames.\n"
        ));
        assert!(prompt.contains("Only these pending levels may be written: L1、L2."));
        assert!(prompt.contains("(1) call track_from_previous;"));
        assert!(prompt.contains("(2) call render_frame(candidates=<returned candidates list, each item keeps its vertebra field>) ONCE as the overview"));
        assert!(prompt.contains("fit_template (<=4 per frame) or render_vertebra (<=2 per frame)"));
        assert!(prompt.contains("conflict=existing_measurement_overlap candidates must NOT be saved directly"));
        assert!(prompt.contains("(4) save every pending level: batch save trusted/verified candidates with save_drafts"));
        assert!(prompt.contains("use mark_missing for genuinely out-of-view/occluded/unclear/conflicting levels"));
        assert!(prompt.contains("Per-frame budgets (runtime-enforced; duplicate/same-param calls rejected): render_frame<=1, render_template<=1, render_vertebra<=2, render_grid+render_landmarks<=1, fit_template<=4."));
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
}
