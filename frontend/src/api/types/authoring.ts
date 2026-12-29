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
