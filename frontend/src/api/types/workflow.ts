import type {
  BranchRecord,
  FrameDetail,
  HistoryState,
  ReviewState,
} from './core';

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
  total?: number;
  truncated?: boolean;
  issues: QCIssue[];
}

export interface QCQuery {
  subject: string;
  series?: string;
  repeat?: string;
  limit?: number;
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
