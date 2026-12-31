import type {
  AgentActionCandidate,
  AgentActionData,
  AgentToolEvent,
} from '../api/types';
import { fmtSigned } from '../geometry';

export type AgentGhostState = 'candidate' | 'draft' | 'missing' | 'conflict';

export interface AgentGhostTransform {
  cx: number;
  cy: number;
  lam: number;
  phi_deg: number;
  angle_deg?: number;
  sign?: number;
}

export interface AgentGhostBeforeTransform {
  cx: number;
  cy: number;
  lam: number;
  phi_deg: number;
}

export interface AgentGhost {
  frame: string;
  series?: string | null;
  vertebra: string;
  state: AgentGhostState;
  transform?: AgentGhostTransform;
  beforeTransform?: AgentGhostBeforeTransform | null;
  templateVersion?: number | null;
  templateSource?: string | null;
  reason?: string | null;
  label?: string | null;
  score?: number | null;
  confidence?: number | null;
  source?: string | null;
  seq: number;
  action?: string | null;
  tool?: string | null;
}

const TOOL_ACTION_MAP: Record<string, string> = {
  render_template: 'select_template',
  render_frame: 'observe_frame',
  render_vertebra: 'observe_vertebra',
  render_grid: 'observe_grid',
  render_landmarks: 'observe_landmarks',
  locate_vertebrae: 'locate',
  render_bone_enhanced: 'observe_bone',
  adjust_candidate: 'transform',
  propose_chain_from_seed: 'propose',
  propose_chain_from_seeds: 'propose',
  track_from_previous: 'track',
  fit_template: 'fit',
  save_draft: 'save_draft',
  save_drafts: 'save_draft',
  mark_missing: 'mark_missing',
  get_frame_context: 'read',
  list_templates: 'read',
  get_annotation_guide: 'read',
  get_qc_issues: 'read',
};

export type AgentActionKind =
  | 'read'
  | 'render'
  | 'observe'
  | 'locate'
  | 'candidate'
  | 'fit'
  | 'adjust'
  | 'save'
  | 'missing'
  | 'error'
  | 'other';

const CANDIDATE_ACTIONS = new Set([
  'observe_frame',
  'observe_vertebra',
  'locate',
  'propose',
  'track',
  'transform',
  'fit',
]);

const OBSERVE_ACTIONS = new Set(['observe_frame', 'observe_vertebra']);

function finiteNumber(value: unknown): number | null {
  return typeof value === 'number' && Number.isFinite(value) ? value : null;
}

function text(value: unknown): string | null {
  return typeof value === 'string' && value.trim() ? value.trim() : null;
}

function ghostKey(frame: string, vertebra: string): string {
  return `${frame}\u0000${vertebra}`;
}

function toTransform(
  raw: Partial<AgentActionCandidate> | null | undefined,
): AgentGhostTransform | null {
  if (!raw || typeof raw !== 'object') return null;
  const cx = finiteNumber(raw.cx);
  const cy = finiteNumber(raw.cy);
  const lam = finiteNumber(raw.lam);
  if (cx === null || cy === null || lam === null) return null;
  const phi = finiteNumber(raw.phi_deg) ?? 0;
  const transform: AgentGhostTransform = {
    cx,
    cy,
    lam,
    phi_deg: phi,
  };
  const angle = finiteNumber(raw.angle_deg);
  if (angle !== null) transform.angle_deg = angle;
  const sign = finiteNumber(raw.sign);
  if (sign !== null) transform.sign = sign;
  return transform;
}

function toBeforeTransform(
  raw: Partial<AgentActionCandidate> | null | undefined,
): AgentGhostBeforeTransform | null {
  if (!raw || typeof raw !== 'object') return null;
  const cx = finiteNumber(raw.cx);
  const cy = finiteNumber(raw.cy);
  const lam = finiteNumber(raw.lam);
  if (cx === null || cy === null || lam === null) return null;
  return {
    cx,
    cy,
    lam,
    phi_deg: finiteNumber(raw.phi_deg) ?? 0,
  };
}

function asCandidates(data: AgentActionData): Partial<AgentActionCandidate>[] {
  const list = Array.isArray(data.candidates)
    ? data.candidates.filter(
        (item): item is AgentActionCandidate =>
          Boolean(item) && typeof item === 'object',
      )
    : [];
  if (list.length > 0) return list;
  if (data.transform && typeof data.transform === 'object') {
    return [data.transform];
  }
  return [];
}

function inferAction(event: AgentToolEvent, data: AgentActionData): string {
  const explicit = text(data.action);
  if (explicit) return explicit;
  const tool = text(data.tool) ?? text(event.name) ?? '';
  return TOOL_ACTION_MAP[tool] ?? tool;
}

/** Classify a tool event for timeline iconography and color coding. */
export function agentActionKind(
  event: AgentToolEvent | null | undefined,
): AgentActionKind {
  if (!event || typeof event !== 'object') return 'other';
  const data = event.data;
  if (!data || typeof data !== 'object') return 'other';
  const action = inferAction(event, data);
  if (
    event.status === 'error' ||
    data.status === 'error' ||
    Boolean(text(data.conflict)) ||
    action === 'error'
  ) {
    return 'error';
  }
  if (action === 'mark_missing') return 'missing';
  if (action === 'save_draft' || action === 'save_drafts') return 'save';
  if (action === 'fit') return 'fit';
  if (action === 'transform' || action === 'adjust_candidate') return 'adjust';
  if (action === 'locate') return 'locate';
  if (action === 'propose' || action === 'track') return 'candidate';
  if (action === 'read' || action === 'context') return 'read';
  if (
    action === 'select_template' ||
    action === 'observe_frame' ||
    action === 'observe_grid' ||
    action === 'observe_landmarks'
  ) {
    return 'render';
  }
  if (action === 'observe_vertebra' || action === 'observe_bone') return 'observe';
  return 'other';
}

/** 1-based model round for a step, when the backend provides it. */
export function agentEventRound(
  event: AgentToolEvent | null | undefined,
): number | null {
  const value = event?.data?.round;
  if (typeof value !== 'number' || !Number.isFinite(value)) return null;
  const round = Math.floor(value);
  return round >= 1 ? round : null;
}

function truncateText(value: string, max: number): string {
  const chars = Array.from(value);
  if (chars.length <= max) return value;
  return `${chars.slice(0, Math.max(1, max - 1)).join('')}…`;
}

const MISSING_REASON_TEXT: Record<string, string> = {
  out_of_view: '出视野',
  occluded: '遮挡',
  blurred: '模糊',
  endplate_not_visible: '终板不可见',
  template_fail: '模板拟合失败',
  other: '其他',
};

/** Localized missing-reason label (UI display only; API keeps raw codes). */
export function formatMissingReason(reason: string | null | undefined): string {
  const raw = text(reason);
  if (!raw) return '';
  return MISSING_REASON_TEXT[raw] ?? raw;
}

/** Translate common backend tool errors into concise Chinese UI copy. */
export function readableAgentError(message: string | null | undefined): string {
  const raw = text(message);
  if (!raw) return '';
  // Newer backend guardrails return already-readable Chinese messages
  // (e.g. 重复调用 / 已达到观察上限); keep them verbatim.
  if (/[\u3400-\u9fff]/.test(raw)) return raw;
  const lower = raw.toLowerCase();
  const only = raw.match(/this task only allows ([A-Z0-9]+); refusing to write ([A-Z0-9]+)/i);
  if (only) return `仅允许写入 ${only[1]}（已拒绝 ${only[2]}）`;
  const pending = raw.match(/^([A-Z0-9]+) is not a pending target level/i);
  if (pending) return `${pending[1]} 不是当前待标注节段`;
  const tool = raw.match(/^tool not available:\s*(.+)$/i);
  if (tool) return `工具不可用：${tool[1]}`;
  const unknown = raw.match(/^unknown vertebra:\s*([A-Za-z0-9]*)/i);
  if (unknown) {
    return unknown[1]
      ? `未知椎体：${unknown[1]}`
      : '缺少椎体参数（请提供 vertebra：L1–S1）';
  }
  const duplicate = raw.match(/^([A-Z0-9]+) was already saved or marked missing/i);
  if (duplicate) return `${duplicate[1]} 本次已写入，不能重复保存`;
  if (lower.includes('candidates must not be empty')) return '候选列表为空';
  if (lower.includes('at most 6 candidates')) return '单次最多保存 6 个候选';
  if (lower.includes('review task is read-only')) return '复核任务为只读';
  if (lower.includes('manual draft') || raw.includes('人工草稿')) return '与人工草稿冲突';
  if (lower.includes('confirmed') || raw.includes('已确认')) return '与已确认记录冲突';
  return raw;
}

/**
 * Compact Chinese reason for canvas ghost chips. The full reason stays in the
 * timeline; the canvas label only needs the short actionable keyword.
 */
export function conciseGhostReason(
  reason: string | null | undefined,
  max = 10,
): string | null {
  const raw = text(reason);
  if (!raw) return null;
  const lower = raw.toLowerCase();
  if (
    lower.includes('manual_draft') ||
    lower.includes('manual draft') ||
    lower.includes('人工草稿') ||
    lower.includes('non-llm measurement draft')
  ) {
    return '人工草稿';
  }
  if (lower.includes('confirmed') || lower.includes('已确认')) return '已确认记录';
  if (lower.includes('duplicate') || lower.includes('重复')) return '重复记录';
  if (
    lower.includes('already_recorded') ||
    lower.includes('existing') ||
    lower.includes('已存在')
  ) {
    return '记录已存在';
  }
  if (
    lower.includes('endplate_not_visible') ||
    lower.includes('endplate not visible') ||
    lower.includes('终板不可见')
  ) {
    return '终板不可见';
  }
  if (lower.includes('occluded') || lower.includes('遮挡')) return '遮挡';
  if (lower.includes('low_confidence') || lower.includes('置信度低')) {
    return '置信度低';
  }
  if (lower.includes('no_template') || lower.includes('缺少模板')) return '缺少模板';
  if (lower.includes('not_visible') || lower.includes('不可见')) return '不可见';
  if (lower === 'out_of_view' || lower.includes('out of view')) return '出视野';
  if (lower === 'blurred' || lower.includes('模糊')) return '模糊';
  if (lower.includes('template_fail') || lower.includes('模板拟合失败')) return '模板失败';
  if (lower.includes('other')) return '其他';
  return truncateText(raw, max);
}

/** True for measurements/drafts created by the LLM agent. */
export function isLlmSource(source: string | null | undefined): boolean {
  return (source ?? '').toLowerCase().startsWith('llm');
}

/**
 * During process replay, hide the saved LLM measurement for a vertebra that
 * also has a ghost at the selected step, so the ghost is readable. Manual
 * measurements are never hidden.
 */
export function shouldHideReplayMeasurement(
  source: string | null | undefined,
  vertebra: string,
  ghostVertebrae: ReadonlySet<string>,
): boolean {
  return isLlmSource(source) && ghostVertebrae.has(vertebra);
}

function pickVertebra(
  data: AgentActionData,
  candidates: Partial<AgentActionCandidate>[],
): string | null {
  return (
    text(data.vertebra) ||
    text(data.transform?.vertebra) ||
    text(candidates[0]?.vertebra) ||
    null
  );
}

function candidateVertebra(
  candidate: Partial<AgentActionCandidate>,
  data: AgentActionData,
  total: number,
): string | null {
  return (
    text(candidate.vertebra) ||
    (total === 1 ? text(data.vertebra) : null) ||
    (total === 1 ? text(data.transform?.vertebra) : null) ||
    null
  );
}

function candidateTemplateVersion(
  candidate: Partial<AgentActionCandidate>,
  data: AgentActionData,
): number | null {
  return (
    finiteNumber(candidate.template_version) ??
    finiteNumber((candidate as Record<string, unknown>).template_version) ??
    finiteNumber(data.template_version)
  );
}

function candidateTemplateSource(
  candidate: Partial<AgentActionCandidate>,
  data: AgentActionData,
): string | null {
  return (
    text(candidate.template_source) ??
    text((candidate as Record<string, unknown>).template_source) ??
    text(data.template_source)
  );
}

function candidateScore(
  candidate: Partial<AgentActionCandidate>,
  data: AgentActionData,
): number | null {
  const direct = finiteNumber(candidate.score);
  if (direct !== null) return direct;
  const fitScore = finiteNumber(data.fit?.score);
  if (fitScore !== null) return fitScore;
  return finiteNumber(data.score);
}

function candidateConfidence(
  candidate: Partial<AgentActionCandidate>,
): number | null {
  return finiteNumber(candidate.confidence);
}

function candidateSource(
  candidate: Partial<AgentActionCandidate>,
  data: AgentActionData,
): string | null {
  return (
    text(candidate.source) ??
    text((candidate as Record<string, unknown>).source) ??
    text(data.source)
  );
}

function reasonText(data: AgentActionData): string | null {
  return text(data.reason) ?? text(data.note) ?? text(data.message);
}

function setCandidateGhost(
  ghosts: Map<string, AgentGhost>,
  event: AgentToolEvent,
  data: AgentActionData,
  action: string,
  frame: string,
  series: string | null,
  tools: string | null,
  candidates: Partial<AgentActionCandidate>[],
): void {
  if (candidates.length === 0) return;
  for (const candidate of candidates) {
    const transform = toTransform(candidate);
    const vertebra = candidateVertebra(candidate, data, candidates.length);
    if (!transform || !vertebra) continue;
    const key = ghostKey(frame, vertebra);
    const existing = ghosts.get(key);
    if (existing?.state === 'draft' && OBSERVE_ACTIONS.has(action)) {
      continue;
    }
    ghosts.set(key, {
      frame,
      series: series ?? existing?.series ?? null,
      vertebra: vertebra,
      state: 'candidate',
      transform,
      beforeTransform: toBeforeTransform(data.before),
      templateVersion: candidateTemplateVersion(candidate, data),
      templateSource: candidateTemplateSource(candidate, data),
      reason: reasonText(data),
      label: null,
      score: candidateScore(candidate, data),
      confidence: candidateConfidence(candidate),
      source: candidateSource(candidate, data),
      seq: event.seq,
      action,
      tool: tools,
    });
  }
}

function setDraftGhosts(
  ghosts: Map<string, AgentGhost>,
  event: AgentToolEvent,
  data: AgentActionData,
  action: string,
  frame: string,
  series: string | null,
  tools: string | null,
  candidates: Partial<AgentActionCandidate>[],
): void {
  for (const candidate of candidates) {
    const transform = toTransform(candidate);
    const vertebra = candidateVertebra(candidate, data, candidates.length);
    if (!transform || !vertebra) continue;
    const key = ghostKey(frame, vertebra);
    const existing = ghosts.get(key);
    ghosts.set(key, {
      frame,
      series: series ?? existing?.series ?? null,
      vertebra,
      state: 'draft',
      transform,
      beforeTransform: null,
      templateVersion: candidateTemplateVersion(candidate, data),
      templateSource: candidateTemplateSource(candidate, data),
      reason: null,
      label: 'AI 草稿',
      score: null,
      seq: event.seq,
      action,
      tool: tools,
    });
  }
}

function setMissingGhost(
  ghosts: Map<string, AgentGhost>,
  event: AgentToolEvent,
  data: AgentActionData,
  action: string,
  frame: string,
  series: string | null,
  tools: string | null,
  candidates: Partial<AgentActionCandidate>[],
): void {
  const vertebra = pickVertebra(data, candidates);
  if (!vertebra) return;
  const key = ghostKey(frame, vertebra);
  const existing = ghosts.get(key);
  const transform =
    toTransform(data.transform) ??
    toTransform(candidates[0]) ??
    existing?.transform;
  const reason = reasonText(data);
  ghosts.set(key, {
    frame,
    series: series ?? existing?.series ?? null,
    vertebra,
    state: 'missing',
    transform,
    beforeTransform: null,
    templateVersion: existing?.templateVersion ?? null,
    templateSource: existing?.templateSource ?? null,
    reason,
    label: 'AI 缺失',
    score: null,
    seq: event.seq,
    action,
    tool: tools,
  });
}

function conflictLabel(conflict: string | null): string {
  if (!conflict) return 'AI 冲突';
  if (conflict === 'manual_draft') return '冲突：人工草稿';
  if (conflict === 'confirmed') return '冲突：已确认记录';
  if (conflict === 'duplicate') return '冲突：重复记录';
  if (conflict === 'existing') return '冲突：记录已存在';
  return `冲突：${conflict}`;
}

function setConflictGhost(
  ghosts: Map<string, AgentGhost>,
  event: AgentToolEvent,
  data: AgentActionData,
  action: string,
  frame: string,
  series: string | null,
  tools: string | null,
  candidates: Partial<AgentActionCandidate>[],
  conflict: string | null,
): void {
  const vertebra = pickVertebra(data, candidates);
  if (!vertebra) return;
  const key = ghostKey(frame, vertebra);
  const existing = ghosts.get(key);
  const candidate = candidates[0];
  const transform =
    toTransform(data.transform) ??
    toTransform(candidate) ??
    existing?.transform;
  const reason = text(data.message) ?? text(data.reason) ?? conflict ?? text(event.detail);
  ghosts.set(key, {
    frame,
    series: series ?? existing?.series ?? null,
    vertebra,
    state: 'conflict',
    transform,
    beforeTransform: null,
    templateVersion:
      (candidate ? candidateTemplateVersion(candidate, data) : null) ??
      existing?.templateVersion ??
      null,
    templateSource:
      (candidate ? candidateTemplateSource(candidate, data) : null) ??
      existing?.templateSource ??
      null,
    reason,
    label: conflictLabel(conflict),
    score: null,
    seq: event.seq,
    action,
    tool: tools,
  });
}

/**
 * Fold structured tool events into per-frame/per-vertebra canvas ghost state.
 * Pure: pass `upToSeq` to replay the process up to a selected timeline step.
 */
export function foldAgentGhosts(
  events: readonly AgentToolEvent[],
  upToSeq?: number | null,
): AgentGhost[] {
  const ghosts = new Map<string, AgentGhost>();
  const limit = typeof upToSeq === 'number' && Number.isFinite(upToSeq) ? upToSeq : null;

  for (const event of events) {
    if (!event || typeof event !== 'object') continue;
    if (limit !== null && event.seq > limit) continue;
    const data = event.data;
    if (!data || typeof data !== 'object') continue;
    const action = inferAction(event, data);
    const frame = text(data.frame);
    if (!frame) continue;
    const series = text(data.series);
    const tools = text(data.tool) ?? text(event.name);
    const candidates = asCandidates(data);
    const conflict = text(data.conflict);
    const statusError = data.status === 'error' || event.status === 'error';

    if (conflict || action === 'error') {
      setConflictGhost(
        ghosts,
        event,
        data,
        action,
        frame,
        series,
        tools,
        candidates,
        conflict,
      );
      continue;
    }
    if (statusError) continue;

    if (action === 'mark_missing') {
      setMissingGhost(ghosts, event, data, action, frame, series, tools, candidates);
      continue;
    }
    if (action === 'save_draft' || action === 'save_drafts') {
      // Partial batch saves keep successful drafts and report skipped
      // vertices separately (e.g. manual draft conflicts). Mark only the
      // skipped vertices as conflicts so saved drafts still render.
      if (Array.isArray(data.skipped) && data.skipped.length > 0) {
        for (const item of data.skipped) {
          const skippedVertebra = text(item?.vertebra);
          if (!skippedVertebra) continue;
          const key = ghostKey(frame, skippedVertebra);
          const existing = ghosts.get(key);
          ghosts.set(key, {
            frame,
            series: series ?? existing?.series ?? null,
            vertebra: skippedVertebra,
            state: 'conflict',
            transform: existing?.transform,
            beforeTransform: null,
            templateVersion: existing?.templateVersion ?? null,
            templateSource: existing?.templateSource ?? null,
            reason: text(item?.reason) ?? text(data.message),
            label: conflictLabel('manual_draft'),
            score: null,
            seq: event.seq,
            action,
            tool: tools,
          });
        }
      }
      setDraftGhosts(ghosts, event, data, action, frame, series, tools, candidates);
      continue;
    }
    if (CANDIDATE_ACTIONS.has(action)) {
      setCandidateGhost(ghosts, event, data, action, frame, series, tools, candidates);
      continue;
    }
    // select_template/observe_grid/observe_landmarks/read and unknown actions
    // do not create or overwrite a ghost.
  }

  return Array.from(ghosts.values());
}

export function ghostsForFrame(
  ghosts: readonly AgentGhost[],
  frame: string | null | undefined,
): AgentGhost[] {
  if (!frame) return [];
  return ghosts.filter((ghost) => ghost.frame === frame);
}

export function actionableEvents(events: readonly AgentToolEvent[]): AgentToolEvent[] {
  return events.filter(
    (event) => event.data != null || event.kind === 'tool',
  );
}

export function latestActionEvent(
  events: readonly AgentToolEvent[],
): AgentToolEvent | null {
  for (let index = events.length - 1; index >= 0; index -= 1) {
    const event = events[index];
    if (event.data != null || event.kind === 'tool') return event;
  }
  return null;
}

export interface TransformSummaryInput {
  cx: number;
  cy: number;
  lam: number;
  phi_deg?: number;
  angle_deg?: number;
}

function formatAngle(value: number): string {
  const rounded = Number(value.toFixed(1));
  return `${Object.is(rounded, -0) ? 0 : rounded}°`;
}

export function transformSummary(
  transform: TransformSummaryInput | null | undefined,
): string {
  if (!transform) return '';
  const cx = finiteNumber(transform.cx);
  const cy = finiteNumber(transform.cy);
  const lam = finiteNumber(transform.lam);
  if (cx === null || cy === null || lam === null) return '';
  const angle =
    finiteNumber(transform.angle_deg) ??
    finiteNumber(transform.phi_deg) ??
    0;
  return `(${Math.round(cx)},${Math.round(cy)}) ×${lam.toFixed(2)} ${formatAngle(angle)}`;
}

function locateWarningText(data: AgentActionData): string | null {
  const warnings = Array.isArray(data.warnings)
    ? data.warnings
        .map((item) => (typeof item === 'string' ? item.trim() : ''))
        .filter(Boolean)
    : [];
  if (warnings.length > 0) return warnings[0];
  return text(data.message) ?? text(data.detail);
}

function describeDelta(data: AgentActionData): string {
  const delta = data.delta;
  if (!delta || typeof delta !== 'object') return '';
  const parts: string[] = [];
  const dx = finiteNumber(delta.dx);
  if (dx !== null) parts.push(`dx${fmtSigned(dx, 0)}`);
  const dy = finiteNumber(delta.dy);
  if (dy !== null) parts.push(`dy${fmtSigned(dy, 0)}`);
  const scale = finiteNumber(delta.scale_factor);
  if (scale !== null) parts.push(`×${scale.toFixed(2)}`);
  const rotate = finiteNumber(delta.rotate_deg);
  if (rotate !== null) parts.push(`${fmtSigned(rotate, 0)}°`);
  return parts.join(' ');
}

function describeCandidatesPlacement(
  verb: string,
  data: AgentActionData,
  candidates: Partial<AgentActionCandidate>[],
): string {
  if (candidates.length === 0) return verb;
  if (candidates.length === 1) {
    const candidate = candidates[0];
    const vertebra = candidateVertebra(candidate, data, 1);
    const summary = transformSummary(candidate as TransformSummaryInput);
    const parts = [verb];
    if (vertebra) parts.push(vertebra);
    if (summary) parts.push(summary);
    return parts.join(' ');
  }
  const names = candidates
    .map((candidate) => candidateVertebra(candidate, data, candidates.length))
    .filter((name): name is string => Boolean(name));
  const count = candidates.length;
  if (names.length > 0) return `${verb} ${count} 个候选（${names.join('、')}）`;
  return `${verb} ${count} 个候选`;
}

/** Short Chinese summary for a timeline step / canvas action. */
export function describeAgentAction(event: AgentToolEvent | null | undefined): string {
  if (!event) return '';
  const data = event.data;
  if (!data || typeof data !== 'object') {
    return text(event.title) ?? text(event.name) ?? 'AI 操作';
  }
  const action = inferAction(event, data);
  const candidates = asCandidates(data);
  const vertebra = pickVertebra(data, candidates);
  const fallback = text(event.title) ?? text(event.name) ?? 'AI 操作';

  if (action === 'select_template') {
    const version = finiteNumber(data.template_version);
    const parts = ['选择模板'];
    if (vertebra) parts.push(vertebra);
    if (version !== null) parts.push(`v${Math.round(version)}`);
    return parts.join(' ');
  }
  if (action === 'transform') {
    const delta = describeDelta(data);
    if (delta) {
      return `${['调整', vertebra].filter(Boolean).join(' ')} ${delta}`;
    }
    const summary =
      transformSummary(data.transform as TransformSummaryInput | null) ||
      transformSummary(candidates[0] as TransformSummaryInput | undefined);
    return `${['调整', vertebra].filter(Boolean).join(' ')}${summary ? ` ${summary}` : ''}`;
  }
  if (action === 'fit') {
    const score =
      finiteNumber(data.fit?.score) ??
      finiteNumber(data.score) ??
      finiteNumber((candidates[0] as Record<string, unknown> | undefined)?.score);
    const head = ['拟合', vertebra].filter(Boolean).join(' ');
    return score !== null ? `${head} (score ${score.toFixed(2)})` : head;
  }
  if (action === 'propose' || action === 'track') {
    const placement = describeCandidatesPlacement('放置', data, candidates);
    if (candidates.length > 0) return placement;
    return action === 'track' ? '跟踪候选' : '生成候选';
  }
  if (action === 'locate') {
    if (candidates.length > 0) {
      const names: string[] = [];
      for (const candidate of candidates) {
        const name = candidateVertebra(candidate, data, candidates.length);
        if (name && !names.includes(name)) names.push(name);
      }
      const head = `定位 ${candidates.length} 个候选`;
      return names.length > 0 ? `${head}（${names.join('、')}）` : head;
    }
    const warning = locateWarningText(data);
    if (warning) return `未定位到候选（${warning}）`;
    return '未定位到候选';
  }
  if (action === 'observe_bone') {
    return '骨增强视图';
  }
  if (action === 'observe_vertebra') {
    if (candidates.length > 0) {
      return describeCandidatesPlacement('放置', data, candidates);
    }
    return ['查看', vertebra].filter(Boolean).join(' ');
  }
  if (action === 'observe_frame') {
    if (candidates.length === 1) {
      return describeCandidatesPlacement('放置', data, candidates);
    }
    const frame = text(data.frame);
    if (candidates.length > 1) {
      return `观察帧 ${frame ?? ''}（${candidates.length} 个候选）`.trim();
    }
    return ['观察帧', frame].filter(Boolean).join(' ');
  }
  if (action === 'observe_grid') {
    return ['观察网格', vertebra].filter(Boolean).join(' ');
  }
  if (action === 'observe_landmarks') {
    return ['观察标志点', vertebra].filter(Boolean).join(' ');
  }
  if (action === 'save_draft' || action === 'save_drafts') {
    const names: string[] = [];
    for (const candidate of candidates) {
      const name = candidateVertebra(candidate, data, candidates.length);
      if (name && !names.includes(name)) names.push(name);
    }
    if (names.length === 0 && vertebra) names.push(vertebra);
    return names.length > 0 ? `保存草稿 ${names.join('、')}` : '保存草稿';
  }
  if (action === 'mark_missing') {
    const rawReason = text(data.reason);
    const reason = rawReason
      ? formatMissingReason(rawReason)
      : text(data.note);
    const head = ['标记缺失', vertebra].filter(Boolean).join(' ');
    return reason ? `${head}（${reason}）` : head;
  }
  if (action === 'error') {
    const message = text(data.message) ?? text(data.reason);
    if (data.conflict) return `AI 冲突：${message ? readableAgentError(message) : data.conflict}`;
    return message ? `AI 操作失败：${readableAgentError(message)}` : 'AI 操作失败';
  }
  if (action === 'read' || action === 'context') {
    return text(data.message) ?? fallback;
  }
  if (data.conflict) {
    return `AI 冲突：${text(data.message) ?? data.conflict}`;
  }
  const message = text(data.message);
  if (message) return message;
  return text(data.tool) ?? fallback;
}

/** Format a positive duration in seconds with one decimal (e.g. 12.3s). */
export function formatAgentDuration(seconds: number | null | undefined): string {
  if (typeof seconds !== 'number' || !Number.isFinite(seconds) || seconds <= 0) {
    return '';
  }
  const rounded = Math.round(seconds * 10) / 10;
  if (rounded <= 0) return '';
  return `${rounded.toFixed(1)}s`;
}

/** Format total token usage compactly, hiding zero/missing values. */
export function formatAgentTokens(total: number | null | undefined): string {
  if (typeof total !== 'number' || !Number.isFinite(total) || total <= 0) {
    return '';
  }
  const value = Math.round(total);
  if (value <= 0) return '';
  if (value >= 10000) {
    return `${(value / 10000).toFixed(1)} 万 tokens`;
  }
  return `${value.toString().replace(/\B(?=(\d{3})+(?!\d))/g, ',')} tokens`;
}

/** Format a millisecond latency as seconds with one decimal. */
export function formatAgentMs(ms: number | null | undefined): string {
  if (typeof ms !== 'number' || !Number.isFinite(ms) || ms <= 0) return '';
  const seconds = ms / 1000;
  if (seconds < 0.05) return '<0.1s';
  return `${seconds.toFixed(1)}s`;
}

/** Compact per-step timing label from optional backend latency fields. */
export function agentStepTiming(
  data: AgentActionData | null | undefined,
): string {
  if (!data || typeof data !== 'object') return '';
  const parts: string[] = [];
  const modelMs = finiteNumber(data.model_ms);
  if (modelMs !== null && modelMs > 0) {
    const formatted = formatAgentMs(modelMs);
    if (formatted) parts.push(`模型 ${formatted}`);
  }
  const toolMs = finiteNumber(data.tool_ms);
  if (toolMs !== null && toolMs > 0) {
    const formatted = formatAgentMs(toolMs);
    if (formatted) parts.push(`工具 ${formatted}`);
  }
  return parts.join(' · ');
}
