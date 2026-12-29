export const VERTEBRAE = ['L1', 'L2', 'L3', 'L4', 'L5', 'S1'] as const;
export type Vertebra = (typeof VERTEBRAE)[number];

export type FrameStatus = 'none' | 'partial' | 'draft' | 'confirmed';
export type ReviewState = 'draft' | 'confirmed';
export type VisibilityStatus = 'measured' | 'missing' | 'not_attempted';
export type Point = [number, number];

export interface HealthResponse {
  ok: boolean;
  version?: string;
  data_root?: string;
}

export interface SeriesInfo {
  name: string;
  kind?: string;
  count: number;
  first?: string;
  last?: string;
}

export interface SubjectSummary {
  name: string;
  path: string;
  series: SeriesInfo[];
  total_images: number;
}

export interface SubjectsResponse {
  subjects: SubjectSummary[];
}

export interface SeriesResponse {
  subject: string;
  series: SeriesInfo[];
}

export interface FrameInfo {
  name: string;
  stem: string;
  status: FrameStatus;
  drafts?: number;
  ai_drafts?: number;
}

export interface FramesResponse {
  subject: string;
  series: string;
  kind?: string;
  count: number;
  offset: number;
  repeat?: string | null;
  frames: FrameInfo[];
}

export interface EndplateInfo {
  angle_deg: number;
  sign: number;
  rms_px?: number;
  span_px?: number;
  arc_indices?: number[];
  arc_points: Point[];
}

export interface TemplateVariant {
  vertebra?: string;
  version: number;
  source_image: string;
  active?: boolean;
  angle_deg: number;
  sign: number;
  area_px2: number;
  linear_size_px: number;
  centroid: Point;
  bbox?: unknown;
  endplate?: EndplateInfo;
  contour: Point[];
  created_at?: string;
  directed_angle_deg?: number;
}

export interface Transform {
  cx: number;
  cy: number;
  lam: number;
  phi_deg: number;
}

export interface Measurement {
  vertebra?: string;
  source?: string;
  template_version?: number;
  template_source?: string;
  contour: Point[];
  centroid: Point;
  angle_deg: number;
  sign: number;
  area_px2: number;
  position_status?: string;
  direction_status?: string;
  missing_reason?: string | null;
  missing_note?: string;
  review_state?: ReviewState;
  directed_angle_deg?: number | null;
  direction_unit?: number[] | null;
  linear_size_px?: number;
  scale_percent?: number;
  area_ratio?: number;
  template_area_px2?: number;
  template_linear_size_px?: number;
  edge_score?: number | null;
  transform?: Transform;
}

export interface MissingRecord {
  vertebra?: string;
  reason?: string;
  position?: string;
  direction?: string;
  note?: string;
  anchor?: Point | null;
  review_state?: ReviewState;
  source?: string;
}

export interface BranchInfo {
  action?: string;
  phase?: string;
  start?: string;
  end?: string;
  label?: string;
}

export interface BranchRecord extends BranchInfo {
  action: string;
  phase: string;
  start: string;
  end: string;
  label?: string;
}

export interface FrameDetail {
  width?: number;
  height?: number;
  image?: string;
  updated_at?: string;
  frame_status?: FrameStatus;
  summary?: {
    recorded?: number;
    total?: number;
    unrecorded?: string[];
    draft?: number;
    missing?: number;
  };
  vertebrae?: Record<string, Measurement>;
  missing?: Record<string, MissingRecord>;
}

export interface HistoryState {
  can_undo?: boolean;
  can_redo?: boolean;
  undo_label?: string | null;
  redo_label?: string | null;
  undo_count?: number;
  redo_count?: number;
}

export interface HistoryResponse extends HistoryState {
  subject: string;
}

export interface HistoryMutationResponse {
  ok: boolean;
  subject: string;
  action: string;
  history: HistoryState;
}

export interface ContextResponse {
  subject: string;
  series: string;
  frame: string;
  frame_stem?: string;
  kind?: string;
  frame_index: number;
  frame_count: number;
  image_size?: [number, number];
  frame_status?: FrameStatus;
  unrecorded?: string[];
  annotations?: Record<string, unknown>;
  missing?: Record<string, unknown>;
  templates?: Record<string, TemplateVariant[]>;
  frame_detail?: FrameDetail;
  branches?: BranchInfo[];
  active_repeat?: string | null;
  repeat_ids?: string[];
  series_meta?: {
    branches?: BranchInfo[];
  } & Record<string, unknown>;
  history?: HistoryState;
  previous_frame?: string | null;
  previous_annotations?: Record<string, Measurement>;
}

export interface SaveMeasurementRequest {
  subject: string;
  series: string;
  frame: string;
  vertebra: Vertebra | string;
  transform: Transform;
  sign?: number;
  template_version?: number;
  template_source?: string;
  review_state?: ReviewState;
  source?: string;
  overwrite_confirmed?: boolean;
  repeat?: string;
}

export interface SaveMeasurementResponse {
  ok?: boolean;
  measurement?: Measurement;
  frame?: FrameDetail;
}

export interface ConfirmRequest {
  subject: string;
  series: string;
  frame: string;
  vertebrae?: string[];
  repeat?: string;
}

export interface DeleteRequest {
  subject: string;
  series: string;
  frame: string;
  vertebra: string;
  repeat?: string;
  overwrite_confirmed?: boolean;
}

export interface MissingRequest {
  subject: string;
  series: string;
  frame: string;
  vertebra: string;
  reason?: string;
  note?: string;
  position?: string;
  direction?: string;
  position_status?: string;
  direction_status?: string;
  review_state?: ReviewState;
  repeat?: string;
}

export interface MissingClearRequest {
  subject: string;
  series: string;
  frame: string;
  vertebra: string;
  repeat?: string;
}

export interface ImageRequest {
  subject: string;
  series: string;
  frame: string;
  mode?: 'display' | 'raw';
  invert?: boolean;
  enhance?: boolean;
  denoise?: boolean;
  temporal_window?: number;
  nonce?: number;
  repeat?: string;
}

export interface TemplateSelectRequest {
  subject: string;
  series: string;
  frame?: string;
  vertebra: string;
  template_version: number;
  template_source: string;
}

export interface TemplateCreateRequest {
  subject: string;
  series: string;
  frame: string;
  vertebra: Vertebra | string;
  contour: Point[];
  arc_indices: [number, number];
  long_arc?: boolean;
  sign?: number;
}

export interface TemplateCreateResponse {
  ok: boolean;
  template: TemplateVariant;
  templates: Record<string, TemplateVariant[]>;
}

export interface TemplateDeleteRequest {
  subject: string;
  vertebra: Vertebra | string;
  source_image: string;
}

export interface TemplatesResponse {
  ok?: boolean;
  templates: Record<string, TemplateVariant[]>;
}

export interface BatchApplyRequest {
  subject: string;
  series: string;
  frame: string;
  vertebra: Vertebra | string;
  count: number;
  repeat?: string;
  all_templates?: boolean;
}

export interface BatchApplyResponse {
  ok?: boolean;
  created?: number;
  skipped?: number;
  failed?: number;
  anchors?: string[];
  vertebrae?: string[];
  all_templates?: boolean;
  by_vertebra?: Record<string, Record<string, unknown>>;
  frame?: FrameDetail;
}

export interface GuidanceSuggestion {
  dx: number;
  dy: number;
  baseline_score: number;
  best_score: number;
  gain: number;
}

export interface GuidanceResponse {
  ok: boolean;
  subject?: string;
  series?: string;
  frame?: string;
  vertebra?: string;
  applied: boolean;
  read_only?: boolean;
  suggestion: GuidanceSuggestion | null;
  current_transform?: Transform;
  suggested_transform?: Transform;
}

export interface ExportSummary {
  subject: string;
  frames: {
    total: number;
    confirmed: number;
    partial: number;
    draft: number;
    none: number;
    with_drafts: number;
    with_ai_drafts: number;
  };
  measurements: {
    total: number;
    confirmed: number;
    draft: number;
    ai_drafts: number;
  };
  missing: {
    total: number;
    confirmed: number;
    draft: number;
    ai_drafts: number;
  };
  drafts_total: number;
  ai_drafts_total: number;
}

export interface CarryRequest {
  subject: string;
  series: string;
  frame: string;
  repeat?: string;
}

export interface CarryResponse {
  ok?: boolean;
  created?: number;
  skipped?: number;
  frame?: FrameDetail;
  [key: string]: unknown;
}

export interface BranchesResponse {
  subject: string;
  series: string;
  branches: BranchRecord[];
}

export interface BranchSaveRequest {
  subject: string;
  series: string;
  action: string;
  phase: string;
  start: string;
  end: string;
  index?: number;
}

export interface BranchDeleteRequest {
  subject: string;
  series: string;
  index: number;
}

export interface QCIssue {
  series: string;
  frame: string;
  vertebra: string;
  kind: string;
  value: number;
  reference: string;
  message: string;
}

export interface QCResponse {
  subject: string;
  count: number;
  issues: QCIssue[];
}

export type ReviewQueueRecordType = 'measurement' | 'missing';

export interface ReviewQueueCounts {
  all: number;
  ai_drafts: number;
  manual_drafts: number;
  missing_drafts: number;
  frames: number;
}

export interface ReviewQueueItem {
  series: string;
  frame: string;
  vertebra: string;
  record_type: ReviewQueueRecordType;
  review_state: ReviewState;
  source?: string | null;
  ai: boolean;
  angle_deg?: number | null;
  lam?: number | null;
  centroid?: number[] | null;
  edge_score?: number | null;
  template_version?: number | null;
  template_source?: string | null;
  missing_reason?: string;
  note?: string;
}

export interface ReviewQueueResponse {
  subject: string;
  count: number;
  truncated: boolean;
  counts: ReviewQueueCounts;
  items: ReviewQueueItem[];
}

export interface RepeatsResponse {
  subject: string;
  series: string;
  frame: string;
  repeat_ids: string[];
}

export interface RepeatDeleteRequest {
  subject: string;
  repeat: string;
}

export interface RepeatDeleteResponse {
  ok: boolean;
  subject: string;
  repeat: string;
  deleted: number;
  history?: HistoryState;
}

export interface RepeatCompareRequest {
  subject: string;
  series: string;
  frame: string;
  repeat: string;
}

export interface RepeatCompareRow {
  vertebra: string;
  status: string;
  distance_px?: number | null;
  angle_diff_deg?: number | null;
  area_ratio?: number | null;
  primary_angle?: number | null;
  repeat_angle?: number | null;
  sign_match?: boolean | null;
  sign_mismatch?: boolean | null;
  primary_review?: string;
  repeat_review?: string;
}

export interface RepeatCompareSummary {
  n?: number;
  mean_distance_px?: number | null;
  max_distance_px?: number | null;
  mean_angle_diff_deg?: number | null;
  max_angle_diff_deg?: number | null;
  mean_area_ratio?: number | null;
  missing_in_repeat?: number;
  missing_in_primary?: number;
  sign_mismatch?: number;
  [key: string]: unknown;
}

export interface RepeatCompareResponse {
  rows: RepeatCompareRow[];
  summary: RepeatCompareSummary;
}

export interface RepeatStats {
  n: number;
  mean: number | null;
  std: number | null;
  max: number | null;
}

export interface RepeatAggregateResponse {
  summary: {
    frames?: number;
    repeats?: number;
    pairs?: number;
    distance?: RepeatStats;
    angle?: RepeatStats;
    area_ratio?: RepeatStats;
    missing_in_repeat?: number;
    missing_in_primary?: number;
    sign_mismatch?: number;
    [key: string]: unknown;
  };
  by_vertebra?: Record<
    string,
    {
      pairs?: number;
      sign_mismatch?: number;
      distance?: RepeatStats;
      angle?: RepeatStats;
      area_ratio?: RepeatStats;
    }
  >;
  rows?: Array<Record<string, unknown>>;
}

export type ExportFormat = 'csv' | 'labelme' | 'branches' | 'all';


// ---------------------------------------------------------------------------
// Built-in agent assistant
// ---------------------------------------------------------------------------
export type AgentTask = 'annotate_vertebra' | 'annotate_frame' | 'review' | 'track_frames';
export type AgentJobStatus = 'queued' | 'running' | 'completed' | 'failed' | 'cancelled';

export interface AgentConfig {
  enabled: boolean;
  configured: boolean;
  provider: string;
  base_url: string;
  model: string;
  has_api_key: boolean;
  key_source: 'env' | 'file' | 'none';
  max_steps: number;
  timeout_s: number;
}

export interface AgentConfigUpdate {
  enabled?: boolean;
  base_url?: string;
  model?: string;
  api_key?: string;
  clear_api_key?: boolean;
  max_steps?: number;
  timeout_s?: number;
}

export interface AgentTestResult {
  ok: boolean;
  error?: string;
  message?: string;
  models?: string[];
  model_available?: boolean | null;
}

export interface AgentToolEvent {
  seq: number;
  kind: string;
  name: string;
  title: string;
  detail: string;
  status: 'running' | 'done' | 'error' | string;
  time: number;
}

export interface AgentFrameSummary {
  frame: string;
  pending: string[];
  drafts: number;
  missing: number;
  skipped: boolean;
}

export interface AgentDraft {
  vertebra: string;
  frame: string;
  series: string;
  angle_deg?: number | null;
  lam?: number | null;
  cx?: number | null;
  cy?: number | null;
  review_state?: string;
  source?: string;
  template_version?: number | null;
  template_source?: string | null;
  edge_score?: number | null;
  input_mode?: string | null;
}

export interface AgentMissing {
  vertebra: string;
  frame: string;
  reason: string;
  note?: string;
  review_state?: string;
  source?: string;
}

export interface AgentUsage {
  prompt_tokens: number;
  completion_tokens: number;
  total_tokens: number;
}

export interface AgentJobResult {
  drafts: AgentDraft[];
  missing: AgentMissing[];
  warnings: string[];
  message: string;
  usage: AgentUsage;
  history_recorded: boolean;
  history_label: string | null;
  frames?: AgentFrameSummary[];
}

export interface AgentJobSnapshot {
  id: string;
  subject: string;
  series: string;
  frame: string;
  repeat: string | null;
  task: AgentTask;
  vertebra: string | null;
  frame_count?: number;
  target_frames?: string[];
  status: AgentJobStatus;
  created_at: number;
  started_at: number | null;
  finished_at: number | null;
  step: number;
  max_steps: number;
  cancel_requested: boolean;
  progress: number;
  events: AgentToolEvent[];
  next_seq: number;
  result: AgentJobResult;
  error: string | null;
  preview_version: number;
  has_preview: boolean;
}

export interface AgentJobsResponse {
  jobs: AgentJobSnapshot[];
}

export interface AgentTrackPreflightFrame {
  frame: string;
  pending: string[];
  skipped: boolean;
  reason: '' | 'already_recorded' | 'no_template' | string;
}

export interface AgentTrackPreflight {
  subject: string;
  series: string;
  frame: string;
  requested_frame_count: number;
  frame_count: number;
  total_pending: number;
  skipped_frames: number;
  frames: AgentTrackPreflightFrame[];
}

export interface AgentCapabilityTestResult {
  ok: boolean;
  tool_calling: boolean;
  vision: boolean;
  detected_color?: string | null;
  message?: string;
  error?: string;
}

export interface AgentJobRequest {
  subject: string;
  series: string;
  frame: string;
  task: AgentTask;
  vertebra?: Vertebra;
  repeat?: string;
  frame_count?: number;
}
