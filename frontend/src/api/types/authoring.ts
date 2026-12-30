import type {
  FrameDetail,
  Measurement,
  Point,
  ReviewState,
  TemplateVariant,
  Transform,
  Vertebra,
} from './core';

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
  overwrite_confirmed?: boolean;
  repeat?: string;
}

export interface MissingClearRequest {
  subject: string;
  series: string;
  frame: string;
  vertebra: string;
  overwrite_confirmed?: boolean;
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
  max_size?: number;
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
  overwrite_drafts?: boolean;
}

export interface BatchApplyResponse {
  ok?: boolean;
  created?: number;
  overwritten?: number;
  skipped?: number;
  failed?: number;
  anchors?: string[];
  vertebrae?: string[];
  all_templates?: boolean;
  overwrite_drafts?: boolean;
  by_vertebra?: Record<string, Record<string, unknown>>;
  frame?: FrameDetail;
}

export interface TemplateListResponse {
  subject: string;
  templates: Record<string, TemplateVariant[]>;
}

export interface TemplateImportRequest {
  subject: string;
  source_subject: string;
  vertebrae?: string[];
  overwrite_existing?: boolean;
}

export interface TemplateImportResponse {
  ok: boolean;
  subject: string;
  source_subject: string;
  imported: Record<string, Array<{ version: number; source_image: string }>>;
  skipped: Array<{ vertebra: string; source_image: string; reason: string }>;
  templates: Record<string, TemplateVariant[]>;
}

export interface TemplateLibraryEntry {
  id: string;
  name: string;
  source_subject: string;
  created_at: string;
  vertebrae: string[];
  templates: Record<string, TemplateVariant[]>;
}

export interface TemplateLibraryResponse {
  entries: TemplateLibraryEntry[];
}

export interface TemplateLibrarySaveRequest {
  subject: string;
  name: string;
  vertebrae?: string[];
  overwrite?: boolean;
}

export interface TemplateLibrarySaveResponse {
  ok: boolean;
  entry: TemplateLibraryEntry;
}

export interface TemplateLibraryImportRequest {
  subject: string;
  entry_id: string;
  vertebrae?: string[];
  overwrite_existing?: boolean;
}

export interface TemplateLibraryImportResponse extends TemplateImportResponse {
  entry_id?: string;
  entry_name?: string;
}

export interface TemplateLibraryDeleteResponse {
  ok: boolean;
  entries: TemplateLibraryEntry[];
}

export interface BatchPreviewRequest {
  subject: string;
  series: string;
  frame: string;
  vertebra: Vertebra | string;
  count: number;
  repeat?: string;
  all_templates?: boolean;
  overwrite_drafts?: boolean;
}

export interface BatchPreviewFrame {
  frame: string;
  index: number;
  planned: string[];
  overwritten?: string[];
  skipped: Array<{ vertebra: string; reason: string }>;
}

export interface BatchPreviewResponse {
  ok: boolean;
  subject: string;
  series: string;
  frame: string;
  repeat?: string | null;
  count_requested: number;
  count_actual: number;
  all_templates: boolean;
  overwrite_drafts?: boolean;
  vertebrae: string[];
  frames: BatchPreviewFrame[];
  total_planned: number;
  total_overwritten?: number;
  total_skipped: number;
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
