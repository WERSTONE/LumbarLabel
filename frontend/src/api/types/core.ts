export const VERTEBRAE = ['L1', 'L2', 'L3', 'L4', 'L5', 'S1'] as const;
export type Vertebra = (typeof VERTEBRAE)[number];

export type FrameStatus = 'none' | 'partial' | 'draft' | 'confirmed';
export type ReviewState = 'draft' | 'confirmed';
export type Point = [number, number];

export interface HealthResponse {
  ok: boolean;
  version?: string;
  data_root?: string;
  data_root_error?: string | null;
}

export interface DataRootScanSeries {
  name: string;
  kind: string;
  count: number;
}

export interface DataRootScanSubject {
  name: string;
  series_count: number;
  image_count: number;
  series: DataRootScanSeries[];
}

export interface DataRootScanResponse {
  path: string;
  exists: boolean;
  is_dir: boolean;
  readable: boolean;
  writable: boolean;
  subject_count: number;
  series_count: number;
  total_images: number;
  subjects: DataRootScanSubject[];
  error: string | null;
}

export interface BackupHealthIssue {
  kind: string;
  path: string;
  detail: string;
}

export interface BackupInfo {
  name: string;
  created_at: string;
  size_bytes: number;
}

export interface BackupStatusResponse {
  subject: string;
  health: {
    ok: boolean;
    issue_count: number;
    issues: BackupHealthIssue[];
    truncated: boolean;
  };
  backups: BackupInfo[];
  last_backup: string | null;
}

export interface BackupCreateResponse {
  ok: boolean;
  subject: string;
  backup: BackupInfo & { files_count: number };
}

export interface BackupRestoreResponse {
  ok: boolean;
  subject: string;
  restored_from: string;
  restored_files: number;
  safety_backup: string | null;
  history?: HistoryState;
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
  data_root?: string;
}

export interface DataRootResponse {
  ok: boolean;
  data_root: string;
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
