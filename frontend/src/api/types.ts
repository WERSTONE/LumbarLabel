export const VERTEBRAE = ['L1', 'L2', 'L3', 'L4', 'L5', 'S1'] as const;
export type Vertebra = (typeof VERTEBRAE)[number];

export type FrameStatus = 'none' | 'partial' | 'draft' | 'confirmed';
export type ReviewState = 'draft' | 'confirmed';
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
}

export interface FramesResponse {
  subject: string;
  series: string;
  kind?: string;
  count: number;
  offset: number;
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
  series_meta?: {
    branches?: BranchInfo[];
  } & Record<string, unknown>;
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
}

export interface DeleteRequest {
  subject: string;
  series: string;
  frame: string;
  vertebra: string;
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
  review_state?: ReviewState;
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
}

export interface TemplateSelectRequest {
  subject: string;
  series: string;
  frame?: string;
  vertebra: string;
  template_version: number;
  template_source: string;
}
