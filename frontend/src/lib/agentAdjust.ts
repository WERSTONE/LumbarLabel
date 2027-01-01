import type {
  AgentActionCandidate,
  AgentActionData,
  AgentJobSnapshot,
  AgentToolEvent,
} from '../api/types';

export interface AdjustTransform {
  cx: number;
  cy: number;
  lam: number;
  phi_deg: number;
  angle_deg?: number;
  sign?: number;
}

export interface AdjustDelta {
  dx?: number;
  dy?: number;
  scale_factor?: number;
  rotate_deg?: number;
}

export interface AdjustPreview {
  seq: number;
  action: string;
  tool: string | null;
  vertebra: string;
  frame: string | null;
  series: string | null;
  transform: AdjustTransform;
  before: AdjustTransform | null;
  delta: AdjustDelta | null;
  templateVersion: number | null;
  templateSource: string | null;
}

export interface ActiveAdjustHighlight {
  jobId: string;
  subject: string;
  series: string;
  frame: string;
  vertebra: string;
  repeat: string | null;
  paused: boolean;
  pausing: boolean;
  instruction: string | null;
  preview: AdjustPreview | null;
  eventCount: number;
}

export interface AdjustFlash {
  id: string;
  subject: string;
  series: string;
  frame: string;
  vertebra: string;
  repeat: string | null;
}

export interface AdjustScope {
  subject: string | null;
  series: string | null;
  frame: string | null;
  repeat: string | null;
}

function finiteNumber(value: unknown): number | null {
  return typeof value === 'number' && Number.isFinite(value) ? value : null;
}

function text(value: unknown): string | null {
  return typeof value === 'string' && value.trim() ? value.trim() : null;
}

function toTransform(
  raw: Partial<AgentActionCandidate> | null | undefined,
): AdjustTransform | null {
  if (!raw || typeof raw !== 'object') return null;
  const cx = finiteNumber(raw.cx);
  const cy = finiteNumber(raw.cy);
  const lam = finiteNumber(raw.lam);
  if (cx === null || cy === null || lam === null) return null;
  const result: AdjustTransform = {
    cx,
    cy,
    lam,
    phi_deg: finiteNumber(raw.phi_deg) ?? 0,
  };
  const angle = finiteNumber(raw.angle_deg);
  if (angle !== null) result.angle_deg = angle;
  const sign = finiteNumber(raw.sign);
  if (sign !== null) result.sign = sign;
  return result;
}

function toDelta(raw: AgentActionData['delta'] | undefined): AdjustDelta | null {
  if (!raw || typeof raw !== 'object') return null;
  const delta: AdjustDelta = {};
  const dx = finiteNumber(raw.dx);
  const dy = finiteNumber(raw.dy);
  const scale = finiteNumber(raw.scale_factor);
  const rotate = finiteNumber(raw.rotate_deg);
  if (dx !== null) delta.dx = dx;
  if (dy !== null) delta.dy = dy;
  if (scale !== null) delta.scale_factor = scale;
  if (rotate !== null) delta.rotate_deg = rotate;
  return Object.keys(delta).length > 0 ? delta : null;
}

function normalizeAction(
  event: AgentToolEvent,
  data: AgentActionData,
): { action: string; tool: string | null } | null {
  if (!data || typeof data !== 'object') return null;
  if (event.status === 'error' || data.status === 'error') return null;
  if (text(data.conflict)) return null;
  const tool = text(data.tool) ?? text(event.name) ?? null;
  const rawAction = text(data.action) ?? tool ?? '';
  let action = rawAction;
  if (action === 'adjust_candidate') action = 'transform';
  if (action === 'fit_template') action = 'fit';
  if (
    tool === 'adjust_candidate' &&
    action !== 'transform' &&
    action !== 'fit'
  ) {
    action = 'transform';
  }
  if (tool === 'fit_template' && action !== 'fit' && action !== 'transform') {
    action = 'fit';
  }
  if (action !== 'transform' && action !== 'fit') return null;
  return { action, tool };
}

function candidateList(data: AgentActionData): Partial<AgentActionCandidate>[] {
  if (Array.isArray(data.candidates)) {
    return data.candidates.filter(
      (item): item is AgentActionCandidate =>
        Boolean(item) && typeof item === 'object',
    );
  }
  return [];
}

function eventVertebra(
  data: AgentActionData,
  transformRaw: Partial<AgentActionCandidate> | null,
  beforeRaw: Partial<AgentActionCandidate> | null,
  candidates: Partial<AgentActionCandidate>[],
  fallback: string,
): string | null {
  return (
    text(data.vertebra) ??
    text(transformRaw?.vertebra) ??
    text(beforeRaw?.vertebra) ??
    text(candidates[0]?.vertebra) ??
    (candidates.length <= 1 ? fallback : null)
  );
}

export function extractAdjustPreview(
  events: readonly AgentToolEvent[],
  job: Pick<AgentJobSnapshot, 'frame' | 'series' | 'vertebra'>,
): { preview: AdjustPreview | null; count: number } {
  const target = text(job.vertebra);
  if (!target) return { preview: null, count: 0 };
  let preview: AdjustPreview | null = null;
  let count = 0;
  for (const event of events) {
    if (!event || typeof event !== 'object') continue;
    const data = event.data;
    if (!data || typeof data !== 'object') continue;
    const info = normalizeAction(event, data);
    if (!info) continue;
    const dataFrame = text(data.frame) ?? text(job.frame);
    if (dataFrame !== job.frame) continue;
    const dataSeries = text(data.series) ?? text(job.series);
    if (dataSeries !== job.series) continue;
    const candidates = candidateList(data);
    const rawTransform =
      data.transform && typeof data.transform === 'object'
        ? data.transform
        : candidates[0] ?? null;
    const rawBefore =
      data.before && typeof data.before === 'object' ? data.before : null;
    const vertebra = eventVertebra(data, rawTransform, rawBefore, candidates, target);
    if (vertebra !== target) continue;
    const transform = toTransform(rawTransform);
    if (!transform) continue;
    count += 1;
    preview = {
      seq: event.seq,
      action: info.action,
      tool: info.tool,
      vertebra,
      frame: dataFrame,
      series: dataSeries,
      transform,
      before: toTransform(rawBefore),
      delta: toDelta(data.delta),
      templateVersion:
        finiteNumber(rawTransform?.template_version) ??
        finiteNumber((data as Record<string, unknown>).template_version),
      templateSource:
        text(rawTransform?.template_source) ??
        text((data as Record<string, unknown>).template_source),
    };
  }
  return { preview, count };
}

/**
 * Map a running job into canvas highlight state only when it is an
 * adjust_annotation job targeting the exact frame/series/subject/repeat scope.
 */
export function resolveActiveAdjust(
  job: AgentJobSnapshot | null | undefined,
  scope: AdjustScope,
): ActiveAdjustHighlight | null {
  if (!job || job.task !== 'adjust_annotation') return null;
  if (job.status !== 'queued' && job.status !== 'running') return null;
  if (!job.vertebra) return null;
  if (!scope.subject || !scope.series || !scope.frame) return null;
  if (job.subject !== scope.subject) return null;
  if (job.series !== scope.series) return null;
  if (job.frame !== scope.frame) return null;
  if ((job.repeat ?? null) !== (scope.repeat ?? null)) return null;
  const { preview, count } = extractAdjustPreview(job.events, job);
  return {
    jobId: job.id,
    subject: job.subject,
    series: job.series,
    frame: job.frame,
    vertebra: job.vertebra,
    repeat: job.repeat ?? null,
    paused: Boolean(job.paused) && job.pause_pending !== true,
    pausing: Boolean(job.pause_pending),
    instruction: job.instruction ?? null,
    preview,
    eventCount: count,
  };
}

export function adjustStatusLabel(highlight: Pick<ActiveAdjustHighlight, 'vertebra' | 'paused' | 'pausing'>): string {
  if (highlight.paused) return `AI 已暂停 · ${highlight.vertebra}`;
  if (highlight.pausing) return `AI 暂停中 · ${highlight.vertebra}`;
  return `AI 调整中 · ${highlight.vertebra}`;
}

export function adjustActivityText(
  highlight: Pick<ActiveAdjustHighlight, 'preview'>,
): string {
  if (!highlight.preview) return '正在检查';
  return highlight.preview.action === 'fit' ? '拟合调整' : '应用调整';
}

export function flashFromFinishedJob(job: AgentJobSnapshot): AdjustFlash | null {
  if (job.task !== 'adjust_annotation') return null;
  if (job.status !== 'completed' && job.status !== 'partial') return null;
  if (!job.vertebra) return null;
  return {
    id: job.id,
    subject: job.subject,
    series: job.series,
    frame: job.frame,
    vertebra: job.vertebra,
    repeat: job.repeat ?? null,
  };
}

export function interpolateAdjustTransform(
  from: AdjustTransform,
  to: AdjustTransform,
  progress: number,
): AdjustTransform {
  const t = Math.min(1, Math.max(0, progress));
  let phiDelta = (to.phi_deg - from.phi_deg + 540) % 360 - 180;
  if (phiDelta === -180) phiDelta = 180;
  const phi = from.phi_deg + phiDelta * t;
  const result: AdjustTransform = {
    cx: from.cx + (to.cx - from.cx) * t,
    cy: from.cy + (to.cy - from.cy) * t,
    lam: from.lam + (to.lam - from.lam) * t,
    phi_deg: ((phi % 360) + 360) % 360,
  };
  if (to.angle_deg !== undefined) {
    const fromAngle = from.angle_deg ?? to.angle_deg;
    let angleDelta = (to.angle_deg - fromAngle + 540) % 360 - 180;
    if (angleDelta === -180) angleDelta = 180;
    result.angle_deg = fromAngle + angleDelta * t;
  }
  if (to.sign !== undefined) result.sign = to.sign;
  return result;
}
