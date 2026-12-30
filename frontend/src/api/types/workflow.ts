import type {
  BranchRecord,
  FrameDetail,
  FrameStatus,
  HistoryState,
  ReviewState,
} from './core';

export interface ExportSummary {
  subject: string;
  scope?: ExportScope;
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
  total?: number;
  truncated?: boolean;
  ignored_count?: number;
  issues: QCIssue[];
}

export interface QCQuery {
  subject: string;
  series?: string;
  repeat?: string;
  limit?: number;
  include_ignored?: boolean;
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
  subject?: string;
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

export interface ReviewQueueQuery {
  subject?: string;
  repeat?: string;
  series?: string;
  kind?: 'all' | 'ai' | 'manual' | 'missing';
  limit?: number;
  offset?: number;
}

export interface ReviewQueueResponse {
  subject?: string;
  count: number;
  offset?: number;
  total?: number;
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

export type ExportFormat = 'csv' | 'labelme' | 'branches' | 'all' | 'qc_report';

export interface ExportScope {
  series?: string;
  frame_start?: string;
  frame_end?: string;
}

export interface ExportHistoryEntry {
  id: string;
  subject: string;
  format: ExportFormat;
  series?: string | null;
  frame_start?: string | null;
  frame_end?: string | null;
  confirmed_only: boolean;
  filename: string;
  created_at: string;
}

export interface ExportHistoryResponse {
  entries: ExportHistoryEntry[];
  total?: number;
}

export interface QCThresholds {
  angle_threshold: number;
  shift_ratio: number;
  lam_ratio: number;
  edge_threshold: number;
}

export interface IgnoredQCIssue {
  series: string;
  frame: string;
  vertebra: string;
  kind: string;
  note: string;
  created_at: string;
}

export interface QCSettingsResponse {
  subject: string;
  thresholds: QCThresholds;
  ignored: IgnoredQCIssue[];
}

export interface CurveMeasurementPoint {
  angle_deg: number;
  directed_angle_deg?: number | null;
  lam: number;
  centroid: [number, number];
  area_px2: number;
  review_state: ReviewState;
  source?: string;
}

export interface CurveFramePoint {
  index: number;
  frame: string;
  stem: string;
  status: FrameStatus;
  recorded: number;
  missing: string[];
  measurements: Record<string, CurveMeasurementPoint>;
}

export interface CurvesResponse {
  subject: string;
  series: string;
  repeat?: string | null;
  vertebrae: string[];
  frames: CurveFramePoint[];
  issues: QCIssue[];
  thresholds: QCThresholds;
}

export interface HistoryLogEntry {
  index: number;
  label: string;
  created_at: string;
  state: 'applied' | 'undone';
  series?: string | null;
  frame?: string | null;
}

export interface HistoryLogResponse extends HistoryState {
  subject: string;
  position: number;
  entries: HistoryLogEntry[];
}
