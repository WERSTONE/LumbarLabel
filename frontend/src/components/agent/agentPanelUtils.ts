import type {
  AgentDraft,
  AgentFrameSummary,
  AgentJobSnapshot,
  AgentMissing,
} from '../../api/types';
import { fmtSigned } from '../../geometry';
import { isAgentRunning } from '../../lib/agentRun';
import {
  formatAgentDuration,
  formatAgentMs,
  formatAgentTokens,
} from '../../lib/agentProcess';

const STATUS_LABELS: Record<string, string> = {
  queued: '排队中',
  running: '运行中',
  completed: '已完成',
  partial: '达到步骤上限',
  failed: '失败',
  cancelled: '已取消',
};

export function readableAgentWarning(warning: string): string {
  const trimmed = warning.trim();
  const exactWarningLabels: Record<string, string> = {
    low_confidence: '整链层级置信度偏低，请人工复核层级',
    rib_cue_unavailable: '肋骨/T12 锚点不可用，层级置信度降低',
    missing_L1: '未定位到 L1（可能视野外或证据不足）',
    missing_L2: '未定位到 L2（可能视野外或证据不足）',
    missing_L5: '未定位到 L5（可能视野外或证据不足）',
  };
  if (exactWarningLabels[trimmed]) return exactWarningLabels[trimmed];
  if (trimmed.startsWith('S1: 未补出')) {
    const tierMatch = trimmed.match(/tier=([^,，)]+)/);
    const tier = tierMatch?.[1]?.trim() ?? '';
    if (tier === 'out_of_fov') return 'S1: 疑似视野外，未补出（请人工核对）';
    if (tier === 'low') return 'S1: 低置信，未补出（建议人工复核）';
    if (tier === 'very_low') return 'S1: 证据不足（低置信），未补出';
    if (tier === 'medium') return 'S1: 中置信，未补出（请复核）';
    return 'S1: 未补出（请人工复核）';
  }
  const confirmedPrefix = '已确认记录未覆盖：';
  if (trimmed.startsWith(confirmedPrefix)) {
    const rest = trimmed
      .slice(confirmedPrefix.length)
      .replace(/^refusing to overwrite confirmed annotation\(s\):\s*/i, '')
      .replace(/;?\s*pass overwrite_confirmed=True to override explicitly.*$/i, '')
      .trim();
    const match = rest.match(/^([LST]\d+)\b/);
    if (match) return `${confirmedPrefix}${match[1]} 为已确认记录，AI 未覆盖`;
    return rest ? `${confirmedPrefix}${rest}` : confirmedPrefix.slice(0, -1);
  }
  const manualPrefix = '人工草稿未覆盖：';
  if (trimmed.startsWith(manualPrefix)) {
    const rest = trimmed
      .slice(manualPrefix.length)
      .replace(/^refusing to overwrite manual draft:\s*/i, '')
      .trim();
    const match = rest.match(/^([LST]\d+)\b/);
    if (match) return `人工草稿未覆盖：${match[1]} 为人工草稿，AI 未覆盖`;
    return `人工草稿未覆盖：${rest}`;
  }
  return trimmed.replace(
    /\s*;?\s*pass overwrite_confirmed=True to override explicitly\.?$/i,
    '',
  );
}

export function agentStatusLabel(
  job: AgentJobSnapshot,
  status: string,
): string {
  if (status === 'partial' && job.step_limit_reached !== true) {
    return '部分完成';
  }
  return STATUS_LABELS[status] ?? status;
}

export function isRunning(job: AgentJobSnapshot | null): boolean {
  return isAgentRunning(job);
}

export function formatJobMetrics(job: AgentJobSnapshot): string {
  if (isRunning(job)) return '';
  const parts: string[] = [];
  const started = job.started_at;
  const finished = job.finished_at;
  if (
    typeof started === 'number' &&
    Number.isFinite(started) &&
    typeof finished === 'number' &&
    Number.isFinite(finished)
  ) {
    const duration = formatAgentDuration(finished - started);
    if (duration) parts.push(duration);
  }
  const tokens = formatAgentTokens(job.result?.usage?.total_tokens);
  if (tokens) parts.push(tokens);
  const rounds = Array.isArray(job.result?.model_rounds)
    ? job.result.model_rounds
    : [];
  let modelMs = 0;
  let toolMs = 0;
  for (const round of rounds) {
    if (!round || typeof round !== 'object') continue;
    if (
      typeof round.model_ms === 'number' &&
      Number.isFinite(round.model_ms) &&
      round.model_ms > 0
    ) {
      modelMs += round.model_ms;
    }
    if (
      typeof round.tool_ms === 'number' &&
      Number.isFinite(round.tool_ms) &&
      round.tool_ms > 0
    ) {
      toolMs += round.tool_ms;
    }
  }
  if (modelMs > 0) parts.push(`模型 ${formatAgentMs(modelMs)}`);
  if (toolMs > 0) parts.push(`工具 ${formatAgentMs(toolMs)}`);
  return parts.join(' · ');
}

export function conflictLabel(conflict: string): string {
  if (conflict === 'manual_draft') return '与人工草稿冲突';
  if (conflict === 'confirmed') return '与已确认记录冲突';
  if (conflict === 'duplicate') return '重复写入';
  if (conflict === 'existing') return '记录已存在';
  return `冲突：${conflict}`;
}

export function taskShortLabel(job: AgentJobSnapshot): string {
  if (job.task === 'annotate_vertebra') return `标注 ${job.vertebra ?? ''}`.trim();
  if (job.task === 'annotate_frame') return '标注当前帧';
  if (job.task === 'adjust_annotation') return `调整 ${job.vertebra ?? ''}`.trim();
  if (job.task === 'track_frames') {
    const count = job.frame_count ?? job.target_frames?.length ?? 0;
    return count ? `批量跟踪 ${count} 帧` : '批量跟踪';
  }
  return '复核当前帧';
}

export function draftMeta(angle: number | null | undefined, lam: number | null | undefined): string {
  const parts: string[] = [];
  if (typeof angle === 'number' && Number.isFinite(angle)) {
    parts.push(`${fmtSigned(angle, 1)}°`);
  }
  if (typeof lam === 'number' && Number.isFinite(lam)) {
    parts.push(`×${lam.toFixed(2)}`);
  }
  return parts.join(' · ');
}

export interface TrackFrameGroup {
  frame: string;
  skipped: boolean;
  drafts: AgentDraft[];
  missing: AgentMissing[];
  summary?: AgentFrameSummary;
}

export function groupTrackResults(job: AgentJobSnapshot): TrackFrameGroup[] {
  const result = job.result;
  const groups: TrackFrameGroup[] = [];
  const byFrame = new Map<string, TrackFrameGroup>();
  const ensure = (frameName: string, summary?: AgentFrameSummary) => {
    let group = byFrame.get(frameName);
    if (!group) {
      group = {
        frame: frameName,
        skipped: Boolean(summary?.skipped),
        drafts: [],
        missing: [],
        summary,
      };
      byFrame.set(frameName, group);
      groups.push(group);
    } else if (summary && !group.summary) {
      group.summary = summary;
      group.skipped = Boolean(summary.skipped);
    }
    return group;
  };
  for (const summary of result.frames ?? []) ensure(summary.frame, summary);
  for (const draft of result.drafts) ensure(draft.frame).drafts.push(draft);
  for (const record of result.missing) ensure(record.frame).missing.push(record);
  return groups;
}
