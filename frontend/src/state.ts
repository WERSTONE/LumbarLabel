import {
  VERTEBRAE,
  type BranchInfo,
  type BranchRecord,
  type ContextResponse,
  type EndplateInfo,
  type FrameDetail,
  type FrameInfo,
  type FrameStatus,
  type HistoryState,
  type Measurement,
  type MissingRecord,
  type Point,
  type QCIssue,
  type TemplateVariant,
  type Transform,
  type Vertebra,
} from './api/types';
import { arcIndices, polygonArea, polygonCentroid } from './geometry';

export interface TemplateChoice {
  source_image: string;
  version: number;
}

export type ImageMode = 'enhanced' | 'denoised' | 'temporal3' | 'temporal8' | 'plain';

export const IMAGE_MODE_OPTIONS: Array<{ value: ImageMode; label: string }> = [
  { value: 'enhanced', label: '增强显示' },
  { value: 'denoised', label: '去噪增强' },
  { value: 'temporal3', label: '时域 3 帧' },
  { value: 'temporal8', label: '时域 8 帧' },
  { value: 'plain', label: '原图显示' },
];

export function imageDisplayOptions(mode: ImageMode): {
  enhance: boolean;
  denoise: boolean;
  temporal_window: number;
} {
  switch (mode) {
    case 'denoised':
      return { enhance: true, denoise: true, temporal_window: 0 };
    case 'temporal3':
      return { enhance: true, denoise: false, temporal_window: 3 };
    case 'temporal8':
      return { enhance: true, denoise: false, temporal_window: 8 };
    case 'plain':
      return { enhance: false, denoise: false, temporal_window: 0 };
    default:
      return { enhance: true, denoise: false, temporal_window: 0 };
  }
}

export function normalizeHistory(raw: unknown): HistoryState {
  if (!isRecord(raw)) return {};
  return {
    can_undo: raw.can_undo === true,
    can_redo: raw.can_redo === true,
    undo_label: typeof raw.undo_label === 'string' ? raw.undo_label : null,
    redo_label: typeof raw.redo_label === 'string' ? raw.redo_label : null,
    undo_count: Number.isFinite(Number(raw.undo_count)) ? Number(raw.undo_count) : 0,
    redo_count: Number.isFinite(Number(raw.redo_count)) ? Number(raw.redo_count) : 0,
  };
}

export const MISSING_REASONS: Array<{ label: string; value: string }> = [
  { label: '出视野', value: 'out_of_view' },
  { label: '遮挡', value: 'occluded' },
  { label: '模糊/低剂量', value: 'blurred' },
  { label: '终板不可见', value: 'endplate_not_visible' },
  { label: '模板适配失败', value: 'template_fail' },
  { label: '其他', value: 'other' },
];

export const MISSING_REASON_LABELS: Record<string, string> = Object.fromEntries(
  MISSING_REASONS.map((item) => [item.value, item.label]),
);

export const FRAME_STATUS_LABELS: Record<FrameStatus, string> = {
  none: '未标注',
  partial: '部分标注',
  draft: '草稿',
  confirmed: '已确认',
};

export const FRAME_STATUS_COLORS: Record<FrameStatus, string> = {
  none: '#636366',
  partial: '#ff9f0a',
  draft: '#ffd60a',
  confirmed: '#30d158',
};

function isRecord(value: unknown): value is Record<string, unknown> {
  return typeof value === 'object' && value !== null && !Array.isArray(value);
}

function num(value: unknown, fallback: number): number {
  const parsed = typeof value === 'number' ? value : Number(value);
  return Number.isFinite(parsed) ? parsed : fallback;
}

function normalizePoint(value: unknown, fallback: Point = [0, 0]): Point {
  if (Array.isArray(value) && value.length >= 2) {
    return [num(value[0], fallback[0]), num(value[1], fallback[1])];
  }
  return fallback;
}

export function normalizePoints(value: unknown): Point[] {
  if (!Array.isArray(value)) return [];
  const points: Point[] = [];
  for (const item of value) {
    if (Array.isArray(item) && item.length >= 2) {
      const x = Number(item[0]);
      const y = Number(item[1]);
      if (Number.isFinite(x) && Number.isFinite(y)) points.push([x, y]);
    }
  }
  return points;
}

function normalizeTransform(value: unknown): Transform | undefined {
  if (!isRecord(value)) return undefined;
  return {
    cx: num(value.cx, 0),
    cy: num(value.cy, 0),
    lam: num(value.lam, 1),
    phi_deg: num(value.phi_deg, 0),
  };
}

export function normalizeTemplate(raw: unknown): TemplateVariant | null {
  if (!isRecord(raw)) return null;
  const contour = normalizePoints(raw.contour);
  const centroidRaw = raw.centroid;
  const centroid = Array.isArray(centroidRaw)
    ? normalizePoint(centroidRaw)
    : contour.length >= 3
      ? polygonCentroid(contour)
      : ([0, 0] as Point);
  const endplateRaw: Record<string, unknown> = isRecord(raw.endplate) ? raw.endplate : {};
  const arcPoints = normalizePoints(endplateRaw.arc_points);
  const sign = Math.trunc(num(raw.sign ?? endplateRaw.sign, 1)) < 0 ? -1 : 1;
  const angle = num(raw.angle_deg ?? endplateRaw.angle_deg, 0);
  const area = num(raw.area_px2, contour.length >= 3 ? polygonArea(contour) : 0);
  const endplate: EndplateInfo = {
    angle_deg: num(endplateRaw.angle_deg, angle),
    sign: Math.trunc(num(endplateRaw.sign, sign)) < 0 ? -1 : 1,
    rms_px: num(endplateRaw.rms_px, 0),
    span_px: num(endplateRaw.span_px, 0),
    arc_indices: Array.isArray(endplateRaw.arc_indices)
      ? endplateRaw.arc_indices.map((item) => num(item, 0))
      : [],
    arc_points: arcPoints,
  };
  return {
    vertebra: typeof raw.vertebra === 'string' ? raw.vertebra : undefined,
    version: Math.trunc(num(raw.version, 1)),
    source_image: typeof raw.source_image === 'string' ? raw.source_image : '',
    active: raw.active === true,
    angle_deg: angle,
    sign,
    area_px2: area,
    linear_size_px: num(raw.linear_size_px, Math.sqrt(Math.max(area, 1e-9))),
    centroid,
    bbox: raw.bbox,
    endplate,
    contour,
    created_at: typeof raw.created_at === 'string' ? raw.created_at : undefined,
    directed_angle_deg:
      raw.directed_angle_deg != null ? num(raw.directed_angle_deg, angle) : undefined,
  };
}

export function normalizeMeasurement(raw: unknown, vertebra?: string): Measurement | null {
  if (!isRecord(raw)) return null;
  const contour = normalizePoints(raw.contour);
  const centroid = Array.isArray(raw.centroid)
    ? normalizePoint(raw.centroid)
    : contour.length >= 3
      ? polygonCentroid(contour)
      : ([0, 0] as Point);
  const sign = Math.trunc(num(raw.sign, 1)) < 0 ? -1 : 1;
  const angle = num(raw.angle_deg, 0);
  return {
    vertebra: typeof raw.vertebra === 'string' ? raw.vertebra : vertebra,
    source: typeof raw.source === 'string' ? raw.source : 'template',
    template_version: Math.trunc(num(raw.template_version, 1)),
    template_source: typeof raw.template_source === 'string' ? raw.template_source : '',
    contour,
    centroid,
    angle_deg: angle,
    sign,
    area_px2: num(raw.area_px2, contour.length >= 3 ? polygonArea(contour) : 0),
    position_status:
      typeof raw.position_status === 'string' ? raw.position_status : 'measured',
    direction_status:
      typeof raw.direction_status === 'string' ? raw.direction_status : 'measured',
    missing_reason:
      typeof raw.missing_reason === 'string' ? raw.missing_reason : null,
    missing_note: typeof raw.missing_note === 'string' ? raw.missing_note : '',
    review_state: raw.review_state === 'draft' ? 'draft' : 'confirmed',
    directed_angle_deg:
      raw.directed_angle_deg != null ? num(raw.directed_angle_deg, angle) : null,
    direction_unit: Array.isArray(raw.direction_unit)
      ? raw.direction_unit.map((item) => num(item, 0))
      : null,
    linear_size_px:
      raw.linear_size_px != null
        ? num(raw.linear_size_px, Math.sqrt(Math.max(num(raw.area_px2, 0), 0)))
        : undefined,
    scale_percent: raw.scale_percent != null ? num(raw.scale_percent, 100) : undefined,
    area_ratio: raw.area_ratio != null ? num(raw.area_ratio, 1) : undefined,
    template_area_px2:
      raw.template_area_px2 != null ? num(raw.template_area_px2, 0) : undefined,
    template_linear_size_px:
      raw.template_linear_size_px != null
        ? num(raw.template_linear_size_px, 0)
        : undefined,
    edge_score: raw.edge_score != null ? num(raw.edge_score, 0) : null,
    transform: normalizeTransform(raw.transform),
  };
}

export function normalizeMissing(raw: unknown, vertebra?: string): MissingRecord | null {
  if (!isRecord(raw)) return null;
  return {
    vertebra: typeof raw.vertebra === 'string' ? raw.vertebra : vertebra,
    reason: typeof raw.reason === 'string' ? raw.reason : 'occluded',
    position: typeof raw.position === 'string' ? raw.position : 'missing',
    direction: typeof raw.direction === 'string' ? raw.direction : 'missing',
    note: typeof raw.note === 'string' ? raw.note : '',
    anchor: Array.isArray(raw.anchor) ? normalizePoint(raw.anchor) : null,
    review_state: raw.review_state === 'draft' ? 'draft' : 'confirmed',
    source: typeof raw.source === 'string' ? raw.source : 'human',
  };
}

export function deriveFrameStatus(detail: FrameDetail): FrameStatus {
  const vertebrae = detail.vertebrae ?? {};
  const missing = detail.missing ?? {};
  const recorded = new Set([...Object.keys(vertebrae), ...Object.keys(missing)]);
  if (recorded.size === 0) return 'none';
  const hasDraft =
    Object.values(vertebrae).some((item) => item.review_state === 'draft') ||
    Object.values(missing).some((item) => item.review_state === 'draft');
  if (hasDraft) return 'draft';
  const incomplete = VERTEBRAE.some((level) => !recorded.has(level));
  return incomplete ? 'partial' : 'confirmed';
}

export function normalizeContext(raw: ContextResponse): ContextResponse {
  const rawDetail = isRecord(raw.frame_detail) ? raw.frame_detail : {};
  const vertebrae: Record<string, Measurement> = {};
  const rawVertebrae = isRecord(rawDetail.vertebrae) ? rawDetail.vertebrae : {};
  for (const [key, value] of Object.entries(rawVertebrae)) {
    const normalized = normalizeMeasurement(value, key);
    if (normalized) vertebrae[key] = normalized;
  }
  const missing: Record<string, MissingRecord> = {};
  const rawMissing = isRecord(rawDetail.missing) ? rawDetail.missing : {};
  for (const [key, value] of Object.entries(rawMissing)) {
    const normalized = normalizeMissing(value, key);
    if (normalized) missing[key] = normalized;
  }
  const detail: FrameDetail = {
    width: num(rawDetail.width, raw.image_size?.[0] ?? 0),
    height: num(rawDetail.height, raw.image_size?.[1] ?? 0),
    image: typeof rawDetail.image === 'string' ? rawDetail.image : raw.frame,
    updated_at: typeof rawDetail.updated_at === 'string' ? rawDetail.updated_at : undefined,
    frame_status: undefined,
    summary: isRecord(rawDetail.summary)
      ? (rawDetail.summary as FrameDetail['summary'])
      : undefined,
    vertebrae,
    missing,
  };
  detail.frame_status = rawDetail.frame_status
    ? normalizeFrameStatus(rawDetail.frame_status)
    : deriveFrameStatus(detail);

  const templates: Record<string, TemplateVariant[]> = {};
  const rawTemplates = isRecord(raw.templates) ? raw.templates : {};
  for (const [key, value] of Object.entries(rawTemplates)) {
    const list = Array.isArray(value) ? value : [];
    const variants = list
      .map((item) => normalizeTemplate(item))
      .filter((item): item is TemplateVariant => item !== null)
      .map((item) => (item.vertebra ? item : { ...item, vertebra: key }));
    if (variants.length > 0) templates[key] = variants;
  }

  const unrecorded =
    Array.isArray(raw.unrecorded)
      ? raw.unrecorded.map(String)
      : VERTEBRAE.filter((level) => !(level in vertebrae) && !(level in missing));

  const previousAnnotations: Record<string, Measurement> = {};
  if (isRecord(raw.previous_annotations)) {
    for (const [key, value] of Object.entries(raw.previous_annotations)) {
      const normalized = normalizeMeasurement(value, key);
      if (normalized) previousAnnotations[key] = normalized;
    }
  }
  const previousFrame =
    typeof raw.previous_frame === 'string' && raw.previous_frame
      ? raw.previous_frame
      : null;

  const width = detail.width ?? 0;
  const height = detail.height ?? 0;
  const rawBranches = Array.isArray(raw.branches)
    ? raw.branches
    : isRecord(raw.series_meta) && Array.isArray(raw.series_meta.branches)
      ? raw.series_meta.branches
      : [];
  const branches: BranchInfo[] = rawBranches
    .filter(isRecord)
    .map((item) => ({
      action: typeof item.action === 'string' ? item.action : undefined,
      phase: typeof item.phase === 'string' ? item.phase : undefined,
      start: typeof item.start === 'string' ? item.start : undefined,
      end: typeof item.end === 'string' ? item.end : undefined,
      label: typeof item.label === 'string' ? item.label : undefined,
    }));

  const frameStatus = raw.frame_status
    ? normalizeFrameStatus(raw.frame_status)
    : detail.frame_status;

  const repeatIds = normalizeRepeatIds(raw.repeat_ids);
  const activeRepeat =
    typeof raw.active_repeat === 'string' && raw.active_repeat
      ? raw.active_repeat
      : null;

  return {
    ...raw,
    subject: raw.subject,
    series: raw.series,
    frame: raw.frame,
    kind: raw.kind,
    frame_index: num(raw.frame_index, 0),
    frame_count: num(raw.frame_count, 0),
    image_size: [width, height],
    frame_status: frameStatus,
    unrecorded,
    templates,
    branches,
    active_repeat: activeRepeat,
    repeat_ids: repeatIds,
    frame_detail: detail,
    history: normalizeHistory(raw.history),
    previous_frame: previousFrame,
    previous_annotations: previousAnnotations,
  };
}

function normalizeFrameStatus(value: unknown): FrameStatus {
  return value === 'partial' || value === 'draft' || value === 'confirmed' || value === 'none'
    ? value
    : 'none';
}

export function resolveTemplateVariant(
  variants: TemplateVariant[] | undefined,
  choice?: TemplateChoice | null,
): TemplateVariant | null {
  if (!variants || variants.length === 0) return null;
  if (choice) {
    const exact = variants.find(
      (variant) =>
        variant.source_image === choice.source_image && variant.version === choice.version,
    );
    if (exact) return exact;
    const bySource = variants.find(
      (variant) => variant.source_image === choice.source_image,
    );
    if (bySource) return bySource;
  }
  return variants.find((variant) => variant.active) ?? variants[0];
}

export function normalizeSourcePath(value: string | undefined | null): string {
  return String(value ?? '').replace(/\\/g, '/');
}

export function isTemplateMismatch(
  measurement: Measurement | null | undefined,
  activeTemplate: TemplateVariant | null | undefined,
): boolean {
  if (!measurement || !activeTemplate) return false;
  const version = measurement.template_version ?? 1;
  if (activeTemplate.version !== version) return true;
  const measuredSource = normalizeSourcePath(measurement.template_source);
  // Legacy annotations may not record template_source; only warn when both
  // sides are known and point at different reference images.
  if (!measuredSource) return false;
  return measuredSource !== normalizeSourcePath(activeTemplate.source_image);
}

export interface FrameStats {
  recorded: number;
  measured: number;
  missing: number;
  drafts: number;
  unrecorded: Vertebra[];
}

export function frameStats(context: ContextResponse | null): FrameStats {
  if (!context) {
    return { recorded: 0, measured: 0, missing: 0, drafts: 0, unrecorded: [...VERTEBRAE] };
  }
  const vertebrae = context.frame_detail?.vertebrae ?? {};
  const missing = context.frame_detail?.missing ?? {};
  const unrecorded = VERTEBRAE.filter(
    (level) => !(level in vertebrae) && !(level in missing),
  );
  const drafts =
    Object.values(vertebrae).filter((item) => item.review_state === 'draft').length +
    Object.values(missing).filter((item) => item.review_state === 'draft').length;
  return {
    recorded: VERTEBRAE.length - unrecorded.length,
    measured: Object.keys(vertebrae).length,
    missing: Object.keys(missing).length,
    drafts,
    unrecorded,
  };
}

export function filterFrames(
  frames: FrameInfo[],
  query: string,
  onlyIncomplete: boolean,
  onlyAiDrafts = false,
): FrameInfo[] {
  const needle = query.trim().toLowerCase();
  return frames.filter((frame, index) => {
    if (onlyIncomplete && frame.status === 'confirmed') return false;
    if (onlyAiDrafts && !((frame.ai_drafts ?? 0) > 0)) return false;
    if (!needle) return true;
    const displayedNumber = String(index + 1).padStart(3, '0');
    return (
      frame.name.toLowerCase().includes(needle) ||
      frame.stem.toLowerCase().includes(needle) ||
      displayedNumber.includes(needle) ||
      String(index + 1) === needle
    );
  });
}

export function frameDraftCounts(detail: FrameDetail | undefined): {
  drafts: number;
  ai_drafts: number;
} {
  let drafts = 0;
  let aiDrafts = 0;
  const records: Array<{ review_state?: string; source?: string }> = [
    ...Object.values(detail?.vertebrae ?? {}),
    ...Object.values(detail?.missing ?? {}),
  ];
  for (const record of records) {
    if (record.review_state !== 'draft') continue;
    drafts += 1;
    if ((record.source ?? '').toLowerCase().startsWith('llm')) aiDrafts += 1;
  }
  return { drafts, ai_drafts: aiDrafts };
}

export function updateFrameStatus(
  frames: FrameInfo[],
  frameName: string | null | undefined,
  status: FrameStatus | undefined,
  counts?: { drafts: number; ai_drafts: number },
): FrameInfo[] {
  if (!frameName || !status) return frames;
  let changed = false;
  const next = frames.map((frame) => {
    if (frame.name !== frameName) return frame;
    let updated = frame;
    if (frame.status !== status) {
      updated = { ...updated, status };
      changed = true;
    }
    if (
      counts &&
      ((frame.drafts ?? 0) !== counts.drafts ||
        (frame.ai_drafts ?? 0) !== counts.ai_drafts)
    ) {
      updated = {
        ...updated,
        drafts: counts.drafts,
        ai_drafts: counts.ai_drafts,
      };
      changed = true;
    }
    return changed ? updated : frame;
  });
  return changed ? next : frames;
}

export function formatMissingReason(reason: string | undefined | null): string {
  if (!reason) return '缺失';
  return MISSING_REASON_LABELS[reason] ?? reason;
}

export const BRANCH_COLORS: Record<string, string> = {
  'flexion|outbound': '#0a84ff',
  'flexion|return': '#64d2ff',
  'flexion|whole': '#5ac8fa',
  'extension|outbound': '#ff9f0a',
  'extension|return': '#ffb340',
  'extension|whole': '#ffd60a',
  'neutral|outbound': '#8e8e93',
  'neutral|return': '#aeaeb2',
  'neutral|whole': '#98989d',
  'other|outbound': '#bf5af2',
  'other|return': '#da8fff',
  'other|whole': '#cf82f5',
};

const ACTION_LABELS: Record<string, string> = {
  flexion: '前屈',
  extension: '后伸',
  neutral: '中立',
  other: '其他',
};

const PHASE_LABELS: Record<string, string> = {
  outbound: '去程',
  return: '回程',
  whole: '整体',
};

export function branchLabel(branch: BranchInfo): string {
  if (branch.label) return branch.label;
  const action = ACTION_LABELS[branch.action ?? ''] ?? branch.action ?? '';
  const phase = PHASE_LABELS[branch.phase ?? ''] ?? branch.phase ?? '';
  return `${action}${phase}` || '分支';
}

export function branchColor(branch: BranchInfo): string {
  const action = branch.action ?? 'other';
  const phase = branch.phase ?? 'whole';
  return BRANCH_COLORS[`${action}|${phase}`] ?? '#8e8e93';
}

export function variantLabel(variant: TemplateVariant): string {
  const name = variant.source_image.replace(/\\/g, '/').split('/').pop() ?? variant.source_image;
  return `${name || '未知来源'} · v${variant.version}`;
}


export type LabelMode = 'full' | 'compact' | 'off';

export interface Candidate {
  vertebra: Vertebra;
  template: TemplateVariant;
  transform: Transform;
  sign: number;
  stage: 'place' | 'transform';
  editing: boolean;
}


// ---------------------------------------------------------------------------
// Phase 2 helpers: template authoring, branches, repeats, QC
// ---------------------------------------------------------------------------

export type TemplateStage = 'contour' | 'endplate' | 'ready';

export interface TemplateDraft {
  vertebra: Vertebra;
  sourceImage: string;
  contour: Point[];
  closed: boolean;
  arcStart: number | null;
  arcEnd: number | null;
  arcLong: boolean;
  sign: number;
  stage: TemplateStage;
  editingSource: string | null;
}

export interface TemplateArcEndpoints {
  start: number;
  end: number;
  long: boolean;
}

export function parseTemplateSource(sourceImage: string): {
  series: string | null;
  frame: string;
} {
  const normalized = normalizeSourcePath(sourceImage).replace(/^\/+/, '');
  const slash = normalized.lastIndexOf('/');
  if (slash <= 0) return { series: null, frame: normalized };
  return { series: normalized.slice(0, slash), frame: normalized.slice(slash + 1) };
}

export function templateArcEndpoints(
  variant: Pick<TemplateVariant, 'contour' | 'endplate'>,
): TemplateArcEndpoints | null {
  const contour = variant.contour ?? [];
  if (contour.length < 2) return null;
  const endplate = variant.endplate;
  if (!endplate) return null;
  let start: number | null = null;
  let end: number | null = null;
  const arcIndicesRaw = endplate.arc_indices ?? [];
  if (arcIndicesRaw.length >= 2) {
    const a = arcIndicesRaw[0];
    const b = arcIndicesRaw[arcIndicesRaw.length - 1];
    if (a >= 0 && a < contour.length && b >= 0 && b < contour.length && a !== b) {
      start = a;
      end = b;
    }
  }
  if (start === null || end === null) {
    const arcPoints = endplate.arc_points ?? [];
    if (arcPoints.length >= 2) {
      const findNearest = (point: Point): number => {
        let best = 0;
        let bestDist = Infinity;
        contour.forEach((candidate, index) => {
          const dist = Math.hypot(candidate[0] - point[0], candidate[1] - point[1]);
          if (dist < bestDist) {
            bestDist = dist;
            best = index;
          }
        });
        return best;
      };
      start = findNearest(arcPoints[0]);
      end = findNearest(arcPoints[arcPoints.length - 1]);
    }
  }
  if (start === null || end === null || start === end) return null;
  let long = false;
  if (arcIndicesRaw.length >= 2) {
    const shortIndices = arcIndices(contour, start, end, false);
    long = !(
      shortIndices.length === arcIndicesRaw.length &&
      shortIndices.every((value, index) => value === arcIndicesRaw[index])
    );
  }
  return { start, end, long };
}

export const BRANCH_ACTION_OPTIONS = [
  { label: '前屈', value: 'flexion' },
  { label: '后伸', value: 'extension' },
  { label: '中立', value: 'neutral' },
  { label: '其他', value: 'other' },
];

export const BRANCH_PHASE_OPTIONS = [
  { label: '去程', value: 'outbound' },
  { label: '回程', value: 'return' },
  { label: '整体', value: 'whole' },
];

export const POSITION_VISIBILITY_OPTIONS = [
  { label: '已测量', value: 'measured' },
  { label: '整椎缺失', value: 'missing' },
  { label: '未评估', value: 'not_attempted' },
];

export const DIRECTION_VISIBILITY_OPTIONS = [
  { label: '已测量', value: 'measured' },
  { label: '方向缺失', value: 'missing' },
  { label: '未评估', value: 'not_attempted' },
];

export const QC_KIND_LABELS: Record<string, string> = {
  angle_jump: '角度跳变',
  centroid_shift: '质心位移',
  lambda_jump: 'λ 跳变',
  sign_flip: '方向翻转',
  low_edge_score: '边缘贴合低',
};

export function qcKindLabel(kind: string): string {
  return QC_KIND_LABELS[kind] ?? kind;
}

export function formatQcValue(issue: Pick<QCIssue, 'kind' | 'value'>): string {
  const value = Number(issue.value);
  if (!Number.isFinite(value)) return '—';
  if (issue.kind === 'angle_jump') return `${value.toFixed(1)}°`;
  if (issue.kind === 'centroid_shift') return `${Math.round(value)} px`;
  if (issue.kind === 'lambda_jump') return `×${value.toFixed(3)}`;
  if (issue.kind === 'low_edge_score') return value.toFixed(2);
  if (issue.kind === 'sign_flip') return '反向';
  return value.toFixed(2);
}

export function qcValueColumnLabel(
  issues: Array<Pick<QCIssue, 'kind'>>,
): string {
  const kinds = new Set(issues.map((issue) => issue.kind));
  if (kinds.size === 1) {
    const [kind] = [...kinds];
    if (kind === 'angle_jump') return '跳变幅度';
    if (kind === 'lambda_jump') return 'λ 跳变幅度';
    if (kind === 'centroid_shift') return '质心位移';
    if (kind === 'low_edge_score') return '边缘贴合得分';
    if (kind === 'sign_flip') return '方向状态';
  }
  return '数值 / 跳变';
}

export function formatQcReference(reference: string | undefined | null): string {
  const value = String(reference ?? '').trim();
  if (!value) return '—';
  return value
    .replace(/edge_score/gi, '边缘贴合')
    .replace(/\bedge\b/gi, '边缘贴合')
    .replace(/>=/g, '≥')
    .replace(/<=/g, '≤')
    .replace(/\s+/g, ' ');
}

export function formatQcMessage(
  issue: Pick<QCIssue, 'kind' | 'reference' | 'message'> & { value?: number },
): string {
  const message = String(issue.message ?? '').trim();
  if (!message) return '—';
  const reference = String(issue.reference ?? '').trim();
  const localized = formatQcReference(reference);
  const normalized = message.toLowerCase();
  if (normalized === reference.toLowerCase() || normalized === localized.toLowerCase()) {
    return '—';
  }
  const kindLabel = qcKindLabel(issue.kind).toLowerCase();
  if (normalized === kindLabel) return '—';
  const value = issue.value;
  if (typeof value === 'number') {
    const duplicate = `${kindLabel} ${formatQcValue({ kind: issue.kind, value })}`.toLowerCase();
    if (normalized === duplicate) return '—';
  }
  return message;
}

export function normalizeRepeatIds(raw: unknown): string[] {
  if (!Array.isArray(raw)) return [];
  const result: string[] = [];
  for (const item of raw) {
    const value = typeof item === 'string' ? item.trim() : '';
    if (value && !result.includes(value)) result.push(value);
  }
  return result;
}

export const REPEAT_ID_PATTERN = /^[A-Za-z0-9._-]{1,64}$/;

export function validateRepeatId(raw: string): string | null {
  const id = raw.trim();
  if (!id) return '请输入盲标编号（如 R2）。';
  if (!REPEAT_ID_PATTERN.test(id)) {
    return '盲标编号仅支持字母、数字、点、下划线和连字符，最多 64 个字符。';
  }
  return null;
}

export function nextRepeatId(ids: readonly string[]): string {
  let max = 1;
  for (const id of ids) {
    const match = /^R(\d+)$/i.exec(id.trim());
    if (match) max = Math.max(max, Number(match[1]));
  }
  return `R${max + 1}`;
}

export function normalizeBranches(raw: unknown): BranchRecord[] {
  if (!Array.isArray(raw)) return [];
  const result: BranchRecord[] = [];
  for (const item of raw) {
    if (!isRecord(item)) continue;
    const action = typeof item.action === 'string' ? item.action : 'other';
    const phase = typeof item.phase === 'string' ? item.phase : 'whole';
    const start = typeof item.start === 'string' ? item.start : '';
    const end = typeof item.end === 'string' ? item.end : '';
    const record: BranchRecord = {
      action,
      phase,
      start,
      end,
      label: typeof item.label === 'string' ? item.label : undefined,
    };
    result.push(record);
  }
  return result;
}


/** Short suffix used in toasts/labels when editing a blind-repeat copy. */
export function repeatScopeSuffix(repeat: string | null | undefined): string {
  return repeat ? `（盲标 ${repeat}）` : '';
}
