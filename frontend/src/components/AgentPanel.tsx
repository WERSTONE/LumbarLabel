import { Fragment, useEffect, useRef, useState, type ReactNode } from 'react';
import { buildAgentPreviewUrl, fetchTrackPreflight, safeErrorMessage } from '../api/client';
import {
  VERTEBRAE,
  type AgentConfig,
  type AgentDraft,
  type AgentFrameSummary,
  type AgentJobRequest,
  type AgentJobSnapshot,
  type AgentMissing,
  type AgentTask,
  type AgentToolEvent,
  type AgentTrackPreflight,
  type ContextResponse,
  type FrameInfo,
  type Vertebra,
} from '../api/types';
import { fmtSigned } from '../geometry';
import {
  dedupeAgentWarnings,
  effectiveAgentStatus,
  isAgentRunning,
} from '../lib/agentRun';
import {
  actionableEvents,
  agentActionKind,
  agentEventRound,
  agentStepTiming,
  describeAgentAction,
  formatAgentDuration,
  formatAgentMs,
  formatAgentTokens,
  formatMissingReason,
  isLlmSource,
  readableAgentError,
  type AgentActionKind,
} from '../lib/agentProcess';
import { MISSING_REASON_LABELS } from '../state';
import { Dropdown } from './Dropdown';
import { Icon, type IconName } from './Icons';

interface AgentPanelProps {
  subject: string | null;
  series: string | null;
  frame: string | null;
  frames: FrameInfo[];
  repeat: string | null;
  vertebra: Vertebra;
  context?: ContextResponse | null;
  config: AgentConfig | null;
  configLoading: boolean;
  configError: string | null;
  job: AgentJobSnapshot | null;
  activeJob?: AgentJobSnapshot | null;
  starting: boolean;
  error: string | null;
  pollError: string | null;
  onRetryPoll: () => void;
  onRetryConfig: () => void;
  onOpenSettings: () => void;
  onStart: (request: AgentJobRequest) => Promise<string | null>;
  onCancel: () => void;
  onJump: (job: AgentJobSnapshot, vertebra: Vertebra, frame?: string) => void;
  onUndoJob: () => void;
  undoneJobId?: string | null;
  canUndoJob: boolean;
  recentJobs: AgentJobSnapshot[];
  onSelectJob: (job: AgentJobSnapshot) => void;
  onClearJob: () => void;
  onRetryJob?: (job: AgentJobSnapshot) => void;
  onOpenReviewQueue?: () => void;
  onViewFrame?: (job: AgentJobSnapshot) => void;
  showProcess?: boolean;
  onToggleShowProcess?: (next: boolean) => void;
  followAgent?: boolean;
  onToggleFollowAgent?: (next: boolean) => void;
  selectedStepSeq?: number | null;
  onSelectStepSeq?: (seq: number | null) => void;
  paused?: boolean;
  onPause?: () => void | Promise<unknown>;
  onResume?: () => void | Promise<unknown>;
  onTakeover?: () => void | Promise<unknown>;
}

const TRACK_COUNT_OPTIONS = [
  { value: '1', label: '1 帧' },
  { value: '3', label: '3 帧' },
  { value: '5', label: '5 帧' },
  { value: '10', label: '10 帧' },
];

const STATUS_LABELS: Record<string, string> = {
  queued: '排队中',
  running: '运行中',
  completed: '已完成',
  partial: '达到步骤上限',
  failed: '失败',
  cancelled: '已取消',
};

const ACTION_KIND_META: Record<
  AgentActionKind,
  { label: string; icon: IconName }
> = {
  read: { label: '读取', icon: 'search' },
  render: { label: '渲染', icon: 'layers' },
  observe: { label: '观察', icon: 'eye' },
  locate: { label: '定位', icon: 'target' },
  candidate: { label: '候选', icon: 'sparkles' },
  fit: { label: '拟合', icon: 'fit' },
  adjust: { label: '调整', icon: 'edit' },
  save: { label: '保存', icon: 'save' },
  missing: { label: '缺失', icon: 'alert' },
  error: { label: '失败', icon: 'alert' },
  other: { label: '操作', icon: 'tag' },
};

function readableAgentWarning(warning: string): string {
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

function renderInlineAgentMarkdown(text: string): ReactNode[] {
  const parts = text.split(/(\*\*[^*]+\*\*|`[^`]+`)/g);
  return parts.map((part, index) => {
    if (part.startsWith('**') && part.endsWith('**') && part.length > 4) {
      return <strong key={index}>{part.slice(2, -2)}</strong>;
    }
    if (part.startsWith('`') && part.endsWith('`') && part.length > 2) {
      return (
        <code key={index} className="agent-md-code">
          {part.slice(1, -1)}
        </code>
      );
    }
    return <Fragment key={index}>{part}</Fragment>;
  });
}

function AgentMessageText({ text }: { text: string }) {
  const lines = text.split(/\r?\n/);
  return (
    <div className="agent-md">
      {lines.map((line, index) => {
        const trimmed = line.trim();
        if (!trimmed) {
          return <div key={index} className="agent-md-spacer" aria-hidden="true" />;
        }
        const bullet = trimmed.match(/^(\d+[.)]|[-*•])\s+(.*)$/);
        if (bullet) {
          return (
            <div key={index} className="agent-md-line is-bullet">
              <span className="agent-md-bullet" aria-hidden="true">
                {bullet[1] === '-' || bullet[1] === '*' || bullet[1] === '•'
                  ? '•'
                  : bullet[1]}
              </span>
              <span className="agent-md-text">
                {renderInlineAgentMarkdown(bullet[2])}
              </span>
            </div>
          );
        }
        return (
          <div key={index} className="agent-md-line">
            <span className="agent-md-text">
              {renderInlineAgentMarkdown(trimmed)}
            </span>
          </div>
        );
      })}
    </div>
  );
}

function agentStatusLabel(
  job: AgentJobSnapshot,
  status: string,
): string {
  if (status === 'partial' && job.step_limit_reached !== true) {
    return '部分完成';
  }
  return STATUS_LABELS[status] ?? status;
}

function AgentStepThumb({
  src,
  alt,
}: {
  src: string;
  alt: string;
}) {
  const [state, setState] = useState<'loading' | 'loaded' | 'error'>('loading');
  useEffect(() => {
    setState('loading');
  }, [src]);
  if (state === 'error') {
    return (
      <span
        className="agent-process-thumb is-fallback"
        role="img"
        aria-label={`${alt}（不可用）`}
        title="预览不可用"
      >
        无预览
      </span>
    );
  }
  const loaded = state === 'loaded';
  return (
    <span
      className={`agent-process-thumb-slot${loaded ? ' is-loaded' : ' is-loading'}`}
    >
      {!loaded ? (
        <span
          className="agent-process-thumb-skeleton"
          role="img"
          aria-label={`${alt}（加载中）`}
        >
          <Icon name="eye" size={12} />
        </span>
      ) : null}
      <img
        className={`agent-process-thumb${loaded ? ' is-loaded' : ''}`}
        src={src}
        alt={alt}
        loading="lazy"
        decoding="async"
        onLoad={() => setState('loaded')}
        onError={() => setState('error')}
      />
    </span>
  );
}

function AgentPreviewPanel({
  job,
}: {
  job: AgentJobSnapshot;
}) {
  const [state, setState] = useState<'loading' | 'loaded' | 'error'>('loading');
  const src = buildAgentPreviewUrl(job.id, job.preview_version);
  useEffect(() => {
    setState('loading');
  }, [src]);
  const failed = state === 'error';
  const loaded = state === 'loaded';
  return (
    <div
      className={`agent-preview${failed ? ' is-fallback' : ''}${
        !failed && !loaded ? ' is-loading' : ''
      }${loaded ? ' is-loaded' : ''}`}
    >
      {failed ? (
        <div className="agent-preview-fallback" role="status">
          <Icon name="alert" size={14} />
          <span>预览不可用</span>
        </div>
      ) : (
        <>
          {!loaded ? (
            <div className="agent-preview-skeleton" role="status">
              <span className="spinner spinner-sm" aria-hidden="true" />
              <span>预览加载中…</span>
            </div>
          ) : null}
          <img
            key={job.preview_version}
            src={src}
            alt={job.repeat ? `盲标 ${job.repeat} · AI 预览图` : 'AI 预览图'}
            loading="lazy"
            decoding="async"
            onLoad={() => setState('loaded')}
            onError={() => setState('error')}
          />
        </>
      )}
    </div>
  );
}

function isRunning(job: AgentJobSnapshot | null): boolean {
  return isAgentRunning(job);
}

function formatJobMetrics(job: AgentJobSnapshot): string {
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

function conflictLabel(conflict: string): string {
  if (conflict === 'manual_draft') return '与人工草稿冲突';
  if (conflict === 'confirmed') return '与已确认记录冲突';
  if (conflict === 'duplicate') return '重复写入';
  if (conflict === 'existing') return '记录已存在';
  return `冲突：${conflict}`;
}

function AgentRunningControls({
  paused,
  pausePending = false,
  cancelRequested,
  onPause,
  onResume,
  onCancel,
  onTakeover,
  stopLabel = '停止',
  stopBusyLabel = '停止中',
  small = false,
}: {
  paused: boolean;
  pausePending?: boolean;
  cancelRequested: boolean;
  onPause?: () => void | Promise<unknown>;
  onResume?: () => void | Promise<unknown>;
  onCancel: () => void;
  onTakeover?: () => void;
  stopLabel?: string;
  stopBusyLabel?: string;
  small?: boolean;
}) {
  const [localPending, setLocalPending] = useState(false);
  const mountedRef = useRef(true);
  useEffect(() => {
    mountedRef.current = true;
    return () => {
      mountedRef.current = false;
    };
  }, []);
  const pausedConfirmed = paused && pausePending !== true;
  const pausing = (Boolean(pausePending) || localPending) && !pausedConfirmed;
  const pauseAction = pausedConfirmed ? onResume : onPause;
  const runAction = (action?: () => void | Promise<unknown>) => {
    if (!action || pausing) return;
    const result = action();
    if (result && typeof (result as PromiseLike<unknown>).then === 'function') {
      setLocalPending(true);
      Promise.resolve(result).finally(() => {
        if (mountedRef.current) setLocalPending(false);
      });
    }
  };
  const sizeClass = small ? 'btn btn-xs' : 'btn agent-control-btn';
  const stopClass = small ? 'btn btn-xs' : 'btn agent-run-btn';
  return (
    <span className={`agent-running-actions${small ? ' is-small' : ''}`}>
      {pauseAction ? (
        <button
          type="button"
          className={`${sizeClass}${small ? '' : ' agent-pause-btn'}${
            pausing ? ' is-pausing' : ''
          }`}
          disabled={cancelRequested || pausing}
          title={
            pausing
              ? '正在等待当前步骤结束并暂停'
              : pausedConfirmed
                ? '继续 AI 任务'
                : '暂停 AI 任务'
          }
          onClick={() => runAction(pauseAction)}
        >
          {pausing ? '暂停中…' : pausedConfirmed ? '继续' : '暂停'}
        </button>
      ) : null}
      <button
        type="button"
        className={stopClass}
        disabled={cancelRequested}
        onClick={onCancel}
      >
        {!small ? <Icon name="stop" size={12} /> : null}
        {cancelRequested ? stopBusyLabel : stopLabel}
      </button>
      {onTakeover ? (
        <button
          type="button"
          className={`${sizeClass}${small ? '' : ' agent-takeover-btn'}`}
          onClick={onTakeover}
        >
          {!small ? <Icon name="target" size={12} /> : null}
          接管
        </button>
      ) : null}
    </span>
  );
}

function toolLabelFor(event: AgentToolEvent, title: string): string {
  return event.name && event.name !== title ? event.name : '';
}

interface AgentProcessTimelineProps {
  job: AgentJobSnapshot;
  running: boolean;
  showProcess: boolean;
  onToggleShowProcess?: (next: boolean) => void;
  followAgent: boolean;
  onToggleFollowAgent?: (next: boolean) => void;
  selectedStepSeq: number | null;
  onSelectStepSeq?: (seq: number | null) => void;
}

function AgentProcessTimeline({
  job,
  running,
  showProcess,
  onToggleShowProcess,
  followAgent,
  onToggleFollowAgent,
  selectedStepSeq,
  onSelectStepSeq,
}: AgentProcessTimelineProps) {
  const listRef = useRef<HTMLOListElement>(null);
  const actionable = actionableEvents(job.events);
  const steps = actionable.length > 0 ? actionable : job.events;
  const stepCount = steps.length;
  const selectedIndex = (() => {
    if (selectedStepSeq == null) return stepCount - 1;
    const index = steps.findIndex((event) => event.seq === selectedStepSeq);
    return index >= 0 ? index : stepCount - 1;
  })();
  const liveMode = selectedStepSeq == null;
  const hasRunningEvent = steps.some((event) => event.status === 'running');
  const stepMeta = steps.map((event) => ({
    event,
    kind: agentActionKind(event),
    round: agentEventRound(event),
  }));
  const roundCounts = new Map<number, number>();
  stepMeta.forEach((item) => {
    if (item.round !== null) {
      roundCounts.set(item.round, (roundCounts.get(item.round) ?? 0) + 1);
    }
  });
  const roundStarts = new Set<number>();
  let previousRound: number | null = null;
  stepMeta.forEach((item, index) => {
    if (
      item.round !== null &&
      item.round !== previousRound &&
      (roundCounts.get(item.round) ?? 0) > 1
    ) {
      roundStarts.add(index);
    }
    if (item.round !== null) previousRound = item.round;
  });

  useEffect(() => {
    if (!showProcess) return;
    const list = listRef.current;
    if (!list) return;
    if (liveMode) {
      if (running) list.scrollTop = list.scrollHeight;
      return;
    }
    if (selectedStepSeq == null) return;
    const target = list.querySelector<HTMLElement>(
      `[data-step-seq="${selectedStepSeq}"]`,
    );
    if (target && typeof target.scrollIntoView === 'function') {
      try {
        target.scrollIntoView({ block: 'nearest' });
      } catch {
        // jsdom or older environments may not support options.
      }
    }
  }, [
    showProcess,
    liveMode,
    running,
    selectedStepSeq,
    stepCount,
    job.id,
    job.events,
  ]);

  const selectStep = (seq: number | null) => {
    onSelectStepSeq?.(seq);
  };
  const goPrev = () => {
    if (selectedIndex > 0) selectStep(steps[selectedIndex - 1].seq);
  };
  const goNext = () => {
    if (selectedIndex >= 0 && selectedIndex < stepCount - 1) {
      selectStep(steps[selectedIndex + 1].seq);
    }
  };
  const prevDisabled = !onSelectStepSeq || selectedIndex <= 0;
  const nextDisabled = !onSelectStepSeq || selectedIndex >= stepCount - 1;
  const liveDisabled = !onSelectStepSeq || liveMode;

  return (
    <section className="agent-process" aria-label="AI 操作过程">
      <div className="agent-process-head">
        <span className="agent-process-title">操作过程</span>
        <div className="agent-process-switches">
          <label className="agent-process-toggle">
            <input
              type="checkbox"
              checked={showProcess}
              onChange={(event) => onToggleShowProcess?.(event.target.checked)}
              disabled={!onToggleShowProcess}
            />
            <span>显示 AI 过程</span>
          </label>
          <label className="agent-process-toggle">
            <input
              type="checkbox"
              checked={followAgent}
              onChange={(event) => onToggleFollowAgent?.(event.target.checked)}
              disabled={!onToggleFollowAgent}
            />
            <span>跟随 AI</span>
          </label>
        </div>
      </div>
      {showProcess ? (
        <>
          <div className="agent-process-toolbar">
            <div className="agent-process-playback" role="group" aria-label="步骤回放">
              <button
                type="button"
                className="btn btn-xs"
                onClick={goPrev}
                disabled={prevDisabled}
                title="上一步"
              >
                上一步
              </button>
              <button
                type="button"
                className="btn btn-xs"
                onClick={goNext}
                disabled={nextDisabled}
                title="下一步"
              >
                下一步
              </button>
              <button
                type="button"
                className={`btn btn-xs${liveMode ? ' is-active' : ''}`}
                onClick={() => selectStep(null)}
                disabled={liveDisabled}
                aria-pressed={liveMode}
                title="回到实时最新"
              >
                实时
              </button>
            </div>
            <span className="agent-process-hint">
              {liveMode
                ? running
                  ? '实时跟随最新步骤'
                  : '显示最终状态'
                : `回放第 ${selectedIndex + 1}/${stepCount} 步`}
            </span>
          </div>
          <ol
            className="agent-steps agent-process-list"
            ref={listRef}
            aria-label="AI 操作步骤"
          >
            {stepMeta.map(({ event, kind, round }, index) => {
              const data = event.data;
              const title = describeAgentAction(event) || event.title;
              const conflict =
                typeof data?.conflict === 'string' && data.conflict.trim()
                  ? data.conflict.trim()
                  : null;
              const skippedCount = Array.isArray(data?.skipped)
                ? data.skipped.length
                : 0;
              const eventError =
                event.status === 'error' ||
                data?.status === 'error' ||
                Boolean(conflict);
              const reasonRaw =
                typeof data?.reason === 'string' && data.reason.trim()
                  ? data.reason.trim()
                  : null;
              const messageRaw =
                typeof data?.message === 'string' && data.message.trim()
                  ? data.message.trim()
                  : null;
              const dataDetailRaw =
                typeof data?.detail === 'string' && data.detail.trim()
                  ? data.detail.trim()
                  : null;
              const warningsRaw = Array.isArray(data?.warnings)
                ? data.warnings
                    .map((item) =>
                      typeof item === 'string' ? item.trim() : '',
                    )
                    .filter(Boolean)
                : [];
              const isLocate = kind === 'locate';
              const locateWarnings = isLocate
                ? Array.from(new Set(warningsRaw))
                : [];
              const detailParts: string[] = [];
              // Conflict rows show a concise Chinese label; errors/detail are
              // translated so raw English API wording stays out of the UI.
              if (!conflict) {
                const candidates: Array<string | null> = [];
                if (event.detail && event.detail !== title) {
                  candidates.push(
                    reasonRaw
                      ? event.detail.split(reasonRaw).join(formatMissingReason(reasonRaw))
                      : event.detail,
                  );
                }
                if (messageRaw && !title.includes(messageRaw)) {
                  candidates.push(
                    eventError ? readableAgentError(messageRaw) : messageRaw,
                  );
                }
                if (dataDetailRaw && !title.includes(dataDetailRaw)) {
                  candidates.push(dataDetailRaw);
                }
                if (reasonRaw) {
                  const reason = formatMissingReason(reasonRaw);
                  if (!title.includes(reason)) candidates.push(reason);
                }
                for (const warning of warningsRaw) {
                  if (!isLocate && !title.includes(warning)) {
                    candidates.push(warning);
                  }
                }
                for (const rawPart of candidates) {
                  if (!rawPart) continue;
                  const part = eventError
                    ? readableAgentError(rawPart)
                    : rawPart;
                  if (
                    part &&
                    !title.includes(part) &&
                    !detailParts.includes(part)
                  ) {
                    detailParts.push(part);
                  }
                }
              }
              if (skippedCount > 0) detailParts.push(`跳过 ${skippedCount} 项`);
              const detail = detailParts.join(' · ');
              const timing = agentStepTiming(data);
              const tooltipDetail = conflict
                ? conflictLabel(conflict)
                : [detail, ...(isLocate ? locateWarnings : [])]
                    .filter(Boolean)
                    .join(' · ');
              const rawTitle = [
                title,
                toolLabelFor(event, title),
                timing,
                tooltipDetail,
              ]
                .filter(Boolean)
                .join(' · ');
              const isError = eventError;
              // Only backend-reported conflicts get conflict styling; plain
              // tool/guardrail failures are shown as errors ("失败").
              const isConflictRow = Boolean(conflict);
              const isSelected = liveMode
                ? index === stepCount - 1
                : event.seq === selectedStepSeq;
              const previewVersion =
                typeof data?.preview_version === 'number' &&
                Number.isFinite(data.preview_version)
                  ? data.preview_version
                  : null;
              const toolLabel = toolLabelFor(event, title);
              const singleRound =
                round !== null && (roundCounts.get(round) ?? 0) <= 1;
              const kindMeta = ACTION_KIND_META[kind];
              const locateCandidates =
                kind === 'locate' && Array.isArray(data?.candidates)
                  ? data.candidates.filter(
                      (candidate): candidate is NonNullable<typeof candidate> =>
                        Boolean(candidate) && typeof candidate === 'object',
                    )
                  : [];
              return (
                <Fragment key={`${event.seq}-${index}`}>
                  {roundStarts.has(index) && round !== null ? (
                    <li
                      className="agent-round-header"
                      role="presentation"
                      data-round={round}
                    >
                      <span>第 {round} 轮</span>
                    </li>
                  ) : null}
                  <li
                    data-step-seq={event.seq}
                    className={`agent-step-row agent-process-step is-${event.status}${
                      isError ? ' is-error' : ''
                    }${isConflictRow ? ' is-conflict' : ''}${
                      isSelected ? ' is-active' : ''
                    } is-kind-${kind}`}
                  >
                    <button
                      type="button"
                      className={`agent-process-step-btn${
                        isSelected ? ' is-active' : ''
                      }`}
                      onClick={() => selectStep(event.seq)}
                      aria-current={isSelected ? 'step' : undefined}
                      title={`第 ${index + 1} 步：${rawTitle}`}
                    >
                      <span className="agent-step-index" aria-hidden="true">
                        {index + 1}
                      </span>
                      <span
                        className={`agent-step-icon is-kind-${kind}`}
                        aria-hidden="true"
                      >
                        {event.status === 'running' ? (
                          <span className="spinner spinner-sm" />
                        ) : (
                          <Icon name={kindMeta.icon} size={12} />
                        )}
                      </span>
                      <span className="agent-process-body">
                        <span className="agent-process-title-row">
                          <span className="agent-step-title" title={title}>
                            {title}
                          </span>
                          {isSelected ? (
                            <span className="agent-step-flag">
                              {liveMode ? '当前' : '回放'}
                            </span>
                          ) : null}
                        </span>
                        <span className="agent-step-meta-row">
                          <span
                            className={`agent-step-kind is-kind-${kind}`}
                          >
                            {kind === 'error' && conflict
                              ? '冲突'
                              : kindMeta.label}
                          </span>
                          {singleRound && round !== null ? (
                            <span
                              className="agent-step-round"
                              title={`模型第 ${round} 轮`}
                            >
                              R{round}
                            </span>
                          ) : null}
                          {toolLabel ? (
                            <span
                              className="agent-process-tool"
                              title={event.name}
                            >
                              {toolLabel}
                            </span>
                          ) : null}
                          {timing ? (
                            <span
                              className="agent-step-timing"
                              title={timing}
                            >
                              {timing}
                            </span>
                          ) : null}
                          {detail ? (
                            <span
                              className="agent-step-detail"
                              title={detail}
                            >
                              {detail}
                            </span>
                          ) : null}
                        </span>
                        {conflict ? (
                          <span className="agent-process-conflict">
                            {conflictLabel(conflict)}
                          </span>
                        ) : null}
                      </span>
                      {previewVersion !== null ? (
                        <AgentStepThumb
                          src={buildAgentPreviewUrl(
                            job.id,
                            previewVersion,
                          )}
                          alt={`步骤 ${event.seq} 预览`}
                        />
                      ) : null}
                    </button>
                    {locateCandidates.length > 0 ? (
                      <div
                        className="agent-locate-list"
                        aria-label="定位候选置信度"
                      >
                        {locateCandidates.map((candidate, candidateIndex) => {
                          const confidence =
                            typeof candidate.confidence === 'number' &&
                            Number.isFinite(candidate.confidence)
                              ? candidate.confidence
                              : null;
                          const scoreValue =
                            typeof candidate.score === 'number' &&
                            Number.isFinite(candidate.score)
                              ? candidate.score
                              : null;
                          let topIndex = -1;
                          let topValue = -Infinity;
                          locateCandidates.forEach((item, itemIndex) => {
                            const value =
                              typeof item.confidence === 'number' &&
                              Number.isFinite(item.confidence)
                                ? item.confidence
                                : typeof item.score === 'number' &&
                                    Number.isFinite(item.score)
                                  ? item.score
                                  : -Infinity;
                            if (value > topValue) {
                              topValue = value;
                              topIndex = itemIndex;
                            }
                          });
                          const isTop = candidateIndex === topIndex && topValue > 0;
                          const isLow =
                            confidence !== null && confidence < 0.5;
                          const confidencePct =
                            confidence !== null
                              ? Math.max(0, Math.min(1, confidence)) * 100
                              : null;
                          const titleParts = [
                            candidate.vertebra,
                            confidence !== null
                              ? `置信 ${(confidence * 100).toFixed(0)}%`
                              : '',
                            typeof candidate.angle_deg === 'number'
                              ? `角度 ${candidate.angle_deg.toFixed(1)}°`
                              : '',
                            typeof candidate.lam === 'number'
                              ? `λ ${candidate.lam.toFixed(2)}`
                              : '',
                            typeof candidate.score === 'number'
                              ? `score ${candidate.score.toFixed(2)}`
                              : '',
                            candidate.template_source ?? '',
                          ].filter(Boolean);
                          return (
                            <span
                              key={`${candidate.vertebra}-${candidate.cx}-${candidate.cy}`}
                              className={`agent-locate-item${
                                isTop ? ' is-top' : ''
                              }${isLow ? ' is-low' : ''}`}
                              title={titleParts.join(' · ')}
                            >
                              <b>{candidate.vertebra}</b>
                              <em>
                                {confidence !== null
                                  ? `${Math.round(confidence * 100)}%`
                                  : scoreValue !== null
                                    ? scoreValue.toFixed(2)
                                    : '—'}
                              </em>
                              {confidencePct !== null ? (
                                <span
                                  className="agent-locate-bar"
                                  aria-hidden="true"
                                >
                                  <span
                                    style={{
                                      width: `${Math.round(confidencePct)}%`,
                                    }}
                                  />
                                </span>
                              ) : null}
                            </span>
                          );
                        })}
                      </div>
                    ) : null}
                    {locateWarnings.length > 0 ? (
                      <div
                        className="agent-locate-warnings"
                        role="status"
                        title={locateWarnings.join('\n')}
                      >
                        {locateWarnings.map((warning, index) => (
                          <span
                            key={index}
                            className="agent-locate-warning"
                          >
                            <Icon name="alert" size={10} />
                            <span>{warning}</span>
                          </span>
                        ))}
                      </div>
                    ) : null}
                  </li>
                </Fragment>
              );
            })}
            {running && !hasRunningEvent ? (
              <li className="agent-step-row agent-process-step is-running is-static">
                <span className="agent-step-icon" aria-hidden="true">
                  <span className="spinner spinner-sm" />
                </span>
                <span className="agent-step-title">分析中</span>
              </li>
            ) : null}
          </ol>
        </>
      ) : null}
    </section>
  );
}

function taskShortLabel(job: AgentJobSnapshot): string {
  if (job.task === 'annotate_vertebra') return `标注 ${job.vertebra ?? ''}`.trim();
  if (job.task === 'annotate_frame') return '标注当前帧';
  if (job.task === 'adjust_annotation') return `调整 ${job.vertebra ?? ''}`.trim();
  if (job.task === 'track_frames') {
    const count = job.frame_count ?? job.target_frames?.length ?? 0;
    return count ? `批量跟踪 ${count} 帧` : '批量跟踪';
  }
  return '复核当前帧';
}

function draftMeta(angle: number | null | undefined, lam: number | null | undefined): string {
  const parts: string[] = [];
  if (typeof angle === 'number' && Number.isFinite(angle)) {
    parts.push(`${fmtSigned(angle, 1)}°`);
  }
  if (typeof lam === 'number' && Number.isFinite(lam)) {
    parts.push(`×${lam.toFixed(2)}`);
  }
  return parts.join(' · ');
}

interface TrackFrameGroup {
  frame: string;
  skipped: boolean;
  drafts: AgentDraft[];
  missing: AgentMissing[];
  summary?: AgentFrameSummary;
}

function groupTrackResults(job: AgentJobSnapshot): TrackFrameGroup[] {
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

function JobView({
  job,
  currentSubject,
  currentFrame,
  onViewFrame,
  canUndoJob,
  starting,
  busy,
  onJump,
  onUndoJob,
  onRetryJob,
  onOpenReviewQueue,
  undone = false,
  showProcess,
  onToggleShowProcess,
  followAgent,
  onToggleFollowAgent,
  selectedStepSeq,
  onSelectStepSeq,
  paused,
}: {
  job: AgentJobSnapshot;
  currentSubject: string | null;
  currentFrame?: string | null;
  onViewFrame?: (job: AgentJobSnapshot) => void;
  canUndoJob: boolean;
  starting: boolean;
  busy: boolean;
  onJump: (job: AgentJobSnapshot, vertebra: Vertebra, frame?: string) => void;
  onUndoJob: () => void;
  onRetryJob?: (job: AgentJobSnapshot) => void;
  onOpenReviewQueue?: () => void;
  undone?: boolean;
  showProcess?: boolean;
  onToggleShowProcess?: (next: boolean) => void;
  followAgent?: boolean;
  onToggleFollowAgent?: (next: boolean) => void;
  selectedStepSeq?: number | null;
  onSelectStepSeq?: (seq: number | null) => void;
  paused?: boolean;
}) {
  const running = isRunning(job);
  const status = effectiveAgentStatus(job);
  const jobPaused = Boolean(paused ?? job.paused);
  const pausePending = Boolean(job.pause_pending);
  const jobPausedConfirmed = running && jobPaused && !pausePending;
  const jobPausing = running && pausePending;
  const showProcessTimeline = showProcess !== false;
  const follow = followAgent === true;
  const stepSeq = selectedStepSeq ?? null;
  const result = job.result;
  const warnings = dedupeAgentWarnings(result.warnings);
  const counts = undone ? 0 : result.drafts.length + result.missing.length;
  const isTrack = job.task === 'track_frames';
  const isAdjust = job.task === 'adjust_annotation';
  const trackGroups = isTrack ? groupTrackResults(job) : [];
  const terminal = !running;
  const statusLabel = agentStatusLabel(job, status);
  const showMessage =
    !undone &&
    (job.task === 'review' ||
      (!counts &&
        Boolean(result.message) &&
        !(terminal && result.message.trim() === statusLabel)));
  const retryable =
    terminal &&
    (status === 'failed' || status === 'cancelled' || status === 'partial');
  const showRetry = !undone && retryable && Boolean(onRetryJob);
  const showReviewQueue =
    !undone && terminal && counts > 0 && Boolean(onOpenReviewQueue);
  const showUndo =
    !undone && terminal && result.history_recorded && canUndoJob;
  const showActions = showRetry || showReviewQueue || showUndo;
  const metricsText = formatJobMetrics(job);

  const renderDraftRow = (draft: AgentDraft, showFrame: boolean) => {
    const level = draft.vertebra as Vertebra;
    const meta = [
      showFrame ? draft.frame : '',
      draftMeta(draft.angle_deg, draft.lam),
    ]
      .filter(Boolean)
      .join(' · ');
    return (
      <button
        key={`draft-${draft.frame}-${draft.vertebra}`}
        type="button"
        className="agent-result-row"
        onClick={() => onJump(job, level, draft.frame)}
        title={`定位到 ${draft.frame} ${draft.vertebra}`}
      >
        <span
          className="status-dot"
          style={{ backgroundColor: '#ffd60a' }}
          aria-hidden="true"
        />
        <span className="agent-result-level">{draft.vertebra}</span>
        <span className="agent-result-meta">{meta}</span>
        <span className="agent-result-state is-draft">AI 草稿</span>
      </button>
    );
  };

  const renderMissingRow = (record: AgentMissing, showFrame: boolean) => {
    const level = record.vertebra as Vertebra;
    const meta = [
      showFrame ? record.frame : '',
      MISSING_REASON_LABELS[record.reason] ?? record.reason,
    ]
      .filter(Boolean)
      .join(' · ');
    return (
      <button
        key={`missing-${record.frame}-${record.vertebra}`}
        type="button"
        className="agent-result-row"
        onClick={() => onJump(job, level, record.frame)}
        title={`定位到 ${record.frame} ${record.vertebra}`}
      >
        <span
          className="status-dot"
          style={{ backgroundColor: '#8e8e93' }}
          aria-hidden="true"
        />
        <span className="agent-result-level">{record.vertebra}</span>
        <span className="agent-result-meta">{meta}</span>
        <span className="agent-result-state is-missing">缺失</span>
      </button>
    );
  };

  return (
    <section className="agent-job" aria-label="AI 助手运行">
      <div className="agent-job-head">
        <span
          className={`agent-status is-${status}${
            jobPausedConfirmed ? ' is-paused' : ''
          }${jobPausing ? ' is-pausing' : ''}`}
          role="status"
          aria-live="polite"
        >
          <span className="agent-status-dot" aria-hidden="true" />
          {job.cancel_requested && running
            ? '停止中…'
            : jobPausing
              ? '暂停中…'
              : jobPausedConfirmed
                ? '已暂停'
                : statusLabel}
        </span>
        <span className="agent-job-head-right">
          {isAdjust && job.vertebra ? (
            <span className="chip chip-accent agent-job-target">
              调整 {job.vertebra}
            </span>
          ) : null}
          {job.repeat ? (
            <span className="chip chip-repeat">盲标 {job.repeat}</span>
          ) : null}
          {job.subject !== currentSubject ? (
            <span
              className="chip chip-muted agent-job-subject"
              title={`${job.subject} · ${job.frame}`}
            >
              {job.subject} · {job.frame}
            </span>
          ) : null}
          {currentFrame && currentFrame !== job.frame ? (
            <button
              type="button"
              className="chip chip-muted agent-job-frame-btn"
              title={`任务帧：${job.frame}，当前查看：${currentFrame}；点击查看任务帧`}
              onClick={() => onViewFrame?.(job)}
            >
              任务帧 {job.frame}
            </button>
          ) : null}
          {running ? (
            <span className="agent-step-count">
              {isTrack
                ? `跟踪 ${result.frames?.length ?? 0}/${job.frame_count ?? job.target_frames?.length ?? 0}`
                : `${job.step}/${job.max_steps}`}
            </span>
          ) : null}
        </span>
      </div>

      {undone ? (
        <div className="agent-undone-note" role="status">
          本次运行已撤销；可通过顶部“重做”恢复，或重新运行任务。
        </div>
      ) : null}

      {isAdjust && job.instruction ? (
        <div className="agent-instruction" title={job.instruction}>
          <Icon name="edit" size={11} />
          <span className="agent-instruction-label">调整说明</span>
          <span className="agent-instruction-text">{job.instruction}</span>
        </div>
      ) : null}

      {job.error &&
      terminal &&
      job.error.trim() !== statusLabel ? (
        <div className="dialog-error agent-error" role="alert">
          {job.error}
        </div>
      ) : null}

      {showMessage && result.message ? (
        <div className="agent-message">
          <AgentMessageText text={result.message} />
        </div>
      ) : null}

      {result.model_note ? (
        <div className="agent-model-note">
          <span className="agent-model-note-label">模型说明</span>
          <AgentMessageText text={result.model_note} />
        </div>
      ) : null}

      {terminal && counts > 0 ? (
        <div className="agent-counts">
          {result.drafts.length > 0 ? (
            <span className="chip chip-green">草稿 {result.drafts.length}</span>
          ) : null}
          {result.missing.length > 0 ? (
            <span className="chip chip-muted">缺失 {result.missing.length}</span>
          ) : null}
          {warnings.length > 0 ? (
            <span className="chip chip-yellow">提示 {warnings.length}</span>
          ) : null}
        </div>
      ) : null}

      {metricsText ? (
        <div className="agent-metrics" title={`运行指标：${metricsText}`}>
          <Icon name="chart" size={11} />
          <span className="agent-metrics-text">{metricsText}</span>
        </div>
      ) : null}

      {showActions ? (
        <div className="agent-result-actions">
          {showRetry ? (
            <button
              type="button"
              className="btn btn-sm agent-retry-btn"
              disabled={busy || starting || !onRetryJob}
              title={
                isTrack
                  ? '继续剩余帧（已完成帧会跳过）'
                  : '重新运行此任务'
              }
              onClick={() => onRetryJob?.(job)}
            >
              <Icon name="refresh" size={13} />
              {isTrack ? '继续剩余帧' : '重试任务'}
            </button>
          ) : null}
          {showReviewQueue ? (
            <button
              type="button"
              className="btn btn-sm btn-accent-soft agent-review-btn"
              onClick={onOpenReviewQueue}
            >
              <Icon name="inbox" size={13} />
              前往待复核队列（{counts}）
            </button>
          ) : null}
          {showUndo ? (
            <button
              type="button"
              className="btn btn-sm agent-undo-btn"
              onClick={onUndoJob}
            >
              <Icon name="undo" size={13} />
              撤销本次运行
            </button>
          ) : null}
        </div>
      ) : null}

      {job.events.length > 0 ? (
        <AgentProcessTimeline
          job={job}
          running={running}
          showProcess={showProcessTimeline}
          onToggleShowProcess={onToggleShowProcess}
          followAgent={follow}
          onToggleFollowAgent={onToggleFollowAgent}
          selectedStepSeq={stepSeq}
          onSelectStepSeq={onSelectStepSeq}
        />
      ) : null}

      {job.has_preview ? <AgentPreviewPanel job={job} /> : null}

      {!undone && terminal && isTrack && trackGroups.length > 0 ? (
        <div className="agent-frames">
          {trackGroups.map((group) => {
            const draftCount = group.summary ? group.summary.drafts : group.drafts.length;
            const missingCount = group.summary ? group.summary.missing : group.missing.length;
            const rightText = group.skipped
              ? '跳过'
              : [
                  draftCount > 0 ? `草稿 ${draftCount}` : '',
                  missingCount > 0 ? `缺失 ${missingCount}` : '',
                ]
                  .filter(Boolean)
                  .join(' · ') || '无草稿';
            return (
              <div key={group.frame} className="agent-frame-group">
                <div className="agent-frame-head">
                  <span className="agent-frame-name" title={group.frame}>
                    {group.frame}
                  </span>
                  <span className="agent-frame-counts">{rightText}</span>
                </div>
                {group.drafts.map((draft) => renderDraftRow(draft, false))}
                {group.missing.map((record) => renderMissingRow(record, false))}
              </div>
            );
          })}
        </div>
      ) : !undone && terminal && !isTrack && counts > 0 ? (
        <div className="agent-results">
          {result.drafts.map((draft) =>
            renderDraftRow(draft, draft.frame !== job.frame),
          )}
          {result.missing.map((record) =>
            renderMissingRow(record, record.frame !== job.frame),
          )}
        </div>
      ) : null}

      {!undone && terminal && warnings.length > 0 ? (
        <div className="agent-warnings">
          {warnings.map((warning, index) => {
            const readable = readableAgentWarning(warning);
            return (
              <div
                key={index}
                className="agent-warning"
                role="status"
                title={readable}
              >
                <Icon name="alert" size={12} />
                <span>{readable}</span>
              </div>
            );
          })}
        </div>
      ) : null}
    </section>
  );
}

type TargetTone =
  | 'ai'
  | 'manual'
  | 'confirmed'
  | 'missing'
  | 'empty'
  | 'unknown'
  | 'repeat';

interface TargetVertebraInfo {
  level: Vertebra;
  statusLabel: string;
  tone: TargetTone;
  hasTemplate: boolean | null;
  templateLabel: string;
  blockedReason: string | null;
  note: string;
  tooltip: string;
}

function buildTargetVertebraInfo(
  level: Vertebra,
  context: ContextResponse | null,
  repeat: string | null,
): TargetVertebraInfo {
  const hasTemplate = context
    ? (context.templates?.[level]?.length ?? 0) > 0
    : null;
  const templateLabel =
    hasTemplate === true ? '有模板' : hasTemplate === false ? '无模板' : '模板未知';
  const templateBlock = hasTemplate === false ? '无模板，无法定位/拟合' : null;

  if (repeat) {
    const blockedReason = templateBlock;
    const note = blockedReason
      ? `${blockedReason}，请改选其他椎体`
      : '仅作用于当前盲标副本，不读取主标注状态';
    return {
      level,
      statusLabel: '盲标副本',
      tone: 'repeat',
      hasTemplate,
      templateLabel,
      blockedReason,
      note,
      tooltip: [level, '盲标副本', templateLabel, blockedReason ?? note].join(' · '),
    };
  }

  if (!context) {
    return {
      level,
      statusLabel: '未知',
      tone: 'unknown',
      hasTemplate,
      templateLabel,
      blockedReason: null,
      note: '当前帧状态未知（上下文未载入），仍可运行',
      tooltip: [level, '未知', templateLabel, '上下文未载入'].join(' · '),
    };
  }

  const detail = context.frame_detail;
  const measurement = detail?.vertebrae?.[level];
  const missing = detail?.missing?.[level];
  let statusLabel = '未标注';
  let tone: TargetTone = 'empty';
  let blockedReason: string | null = null;

  if (measurement) {
    const isDraft = measurement.review_state === 'draft';
    if (!isDraft) {
      statusLabel = '已确认';
      tone = 'confirmed';
      blockedReason = '已确认记录不会被 AI 覆盖';
    } else if (isLlmSource(measurement.source)) {
      statusLabel = 'AI 草稿';
      tone = 'ai';
    } else {
      statusLabel = '人工草稿';
      tone = 'manual';
      blockedReason = '人工草稿不会被 AI 覆盖';
    }
  } else if (missing) {
    const isDraft = missing.review_state === 'draft';
    if (!isDraft) {
      statusLabel = '缺失 · 已确认';
      tone = 'confirmed';
      blockedReason = '已确认缺失记录不会被 AI 覆盖';
    } else if (isLlmSource(missing.source)) {
      statusLabel = '缺失 · AI 草稿';
      tone = 'missing';
    } else {
      statusLabel = '缺失 · 人工草稿';
      tone = 'manual';
      blockedReason = '人工缺失草稿不会被 AI 覆盖';
    }
  }

  if (templateBlock) {
    blockedReason = blockedReason
      ? `${blockedReason}；${templateBlock}`
      : templateBlock;
    if (tone === 'empty') tone = 'unknown';
  }

  const note = blockedReason
    ? `${blockedReason}，请改选其他椎体`
    : tone === 'ai'
      ? 'AI 可替换自己生成的草稿'
      : 'AI 仅生成草稿，不会自动确认';
  return {
    level,
    statusLabel,
    tone,
    hasTemplate,
    templateLabel,
    blockedReason,
    note,
    tooltip: [
      level,
      statusLabel,
      templateLabel,
      blockedReason ?? note,
    ].join(' · '),
  };
}

export function AgentPanel({
  subject,
  series,
  frame,
  frames,
  repeat,
  vertebra,
  context = null,
  config,
  configLoading,
  configError,
  job,
  activeJob = null,
  starting,
  error,
  pollError,
  onRetryPoll,
  onRetryConfig,
  onOpenSettings,
  onStart,
  onCancel,
  onJump,
  onUndoJob,
  undoneJobId = null,
  canUndoJob,
  recentJobs,
  onSelectJob,
  onClearJob,
  onRetryJob,
  onOpenReviewQueue,
  onViewFrame,
  showProcess = true,
  onToggleShowProcess,
  followAgent = false,
  onToggleFollowAgent,
  selectedStepSeq = null,
  onSelectStepSeq,
  paused,
  onPause,
  onResume,
  onTakeover,
}: AgentPanelProps) {
  const [task, setTask] = useState<AgentTask>('annotate_vertebra');
  const [targetVertebra, setTargetVertebra] = useState<Vertebra>(vertebra);
  const [targetEdited, setTargetEdited] = useState(false);
  const [trackCount, setTrackCount] = useState('3');
  const [preflight, setPreflight] = useState<AgentTrackPreflight | null>(null);
  const [preflightLoading, setPreflightLoading] = useState(false);
  const [preflightError, setPreflightError] = useState<string | null>(null);
  const [preflightRetryKey, setPreflightRetryKey] = useState(0);

  useEffect(() => {
    if (repeat && task === 'track_frames') setTask('annotate_vertebra');
  }, [repeat, task]);

  // Follow the toolbar active vertebra until the user explicitly picks one.
  useEffect(() => {
    if (!targetEdited) setTargetVertebra(vertebra);
  }, [vertebra, targetEdited]);

  const frameContext =
    context &&
    context.subject === subject &&
    context.series === series &&
    context.frame === frame
      ? context
      : null;
  const rawTargetInfoByLevel = Object.fromEntries(
    VERTEBRAE.map((level) => [
      level,
      buildTargetVertebraInfo(level, frameContext, repeat),
    ]),
  ) as Record<Vertebra, TargetVertebraInfo>;
  const allTargetsBlocked = VERTEBRAE.every(
    (level) => Boolean(rawTargetInfoByLevel[level].blockedReason),
  );
  const targetInfoByLevel = Object.fromEntries(
    VERTEBRAE.map((level) => {
      const info = rawTargetInfoByLevel[level];
      if (allTargetsBlocked && info.blockedReason) {
        return [
          level,
          {
            ...info,
            note: '本帧全部椎体已有记录或不可用，无可标注目标',
          },
        ];
      }
      return [level, info];
    }),
  ) as Record<Vertebra, TargetVertebraInfo>;
  const selectedTargetInfo = targetInfoByLevel[targetVertebra];
  const targetBlocked =
    task === 'annotate_vertebra' ? selectedTargetInfo.blockedReason : null;
  const frameRecordedCount =
    frameContext && !repeat
      ? VERTEBRAE.filter((level) => {
          const detail = frameContext.frame_detail;
          return Boolean(
            detail?.vertebrae?.[level] || detail?.missing?.[level],
          );
        }).length
      : null;
  const frameAllRecorded =
    task === 'annotate_frame' &&
    !repeat &&
    frameRecordedCount !== null &&
    frameRecordedCount === VERTEBRAE.length;
  const taskBlockedReason =
    task === 'annotate_vertebra'
      ? targetBlocked
        ? allTargetsBlocked
          ? '本帧全部椎体已有记录或不可用，无可标注目标'
          : targetBlocked
        : null
      : frameAllRecorded
        ? '本帧全部椎体已有记录，无待标注节段'
        : null;

  const configured = Boolean(config?.configured);
  const activeRunning =
    activeJob !== null &&
    (activeJob.status === 'queued' || activeJob.status === 'running');
  const activeSameScope = Boolean(
    activeJob &&
      activeJob.subject === subject &&
      (activeJob.repeat ?? null) === (repeat ?? null),
  );
  const foreignActive = activeRunning && !activeSameScope ? activeJob : null;
  const running = isRunning(job) || (activeRunning && activeSameScope);
  const controlJob = activeSameScope && activeJob ? activeJob : job;
  const activeCancelRequested = Boolean(controlJob?.cancel_requested);
  const activePaused = Boolean(paused ?? controlJob?.paused);
  const activePausePending = Boolean(controlJob?.pause_pending);
  const foreignPaused = Boolean(paused ?? foreignActive?.paused);
  const foreignPausePending = Boolean(foreignActive?.pause_pending);
  const trackActive = task === 'track_frames' && !repeat;
  const currentIndex = frame
    ? frames.findIndex((item) => item.name === frame || item.stem === frame)
    : -1;
  const trackTargets =
    trackActive && currentIndex >= 0
      ? frames
          .slice(currentIndex + 1, currentIndex + 1 + Number(trackCount))
          .map((item) => item.name)
      : [];
  const noTrackTargets = trackActive && trackTargets.length === 0;

  useEffect(() => {
    if (
      task !== 'track_frames' ||
      repeat ||
      !subject ||
      !series ||
      !frame ||
      trackTargets.length === 0
    ) {
      setPreflight(null);
      setPreflightLoading(false);
      setPreflightError(null);
      return;
    }
    let cancelled = false;
    setPreflight(null);
    setPreflightError(null);
    setPreflightLoading(true);
    fetchTrackPreflight({
      subject,
      series,
      frame,
      frame_count: Number(trackCount),
    })
      .then((result) => {
        if (cancelled) return;
        setPreflight(result);
        setPreflightError(null);
      })
      .catch((err) => {
        if (cancelled) return;
        setPreflight(null);
        setPreflightError(safeErrorMessage(err));
      })
      .finally(() => {
        if (!cancelled) setPreflightLoading(false);
      });
    return () => {
      cancelled = true;
    };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [task, trackCount, subject, series, frame, frames, repeat, preflightRetryKey]);

  const validPreflight =
    preflight &&
    task === 'track_frames' &&
    !repeat &&
    preflight.subject === subject &&
    preflight.series === series &&
    preflight.frame === frame &&
    preflight.requested_frame_count === Number(trackCount)
      ? preflight
      : null;
  const preflightNoPending = validPreflight ? validPreflight.total_pending === 0 : false;
  const preflightPending =
    task === 'track_frames' &&
    !repeat &&
    !noTrackTargets &&
    Boolean(subject && series && frame);
  const preflightUnavailable =
    preflightPending &&
    (preflightLoading || Boolean(preflightError) || !validPreflight);
  const disabledRun =
    starting ||
    running ||
    Boolean(foreignActive) ||
    !configured ||
    !subject ||
    !series ||
    !frame ||
    Boolean(taskBlockedReason) ||
    noTrackTargets ||
    preflightNoPending ||
    preflightUnavailable;
  const runDisabledReason = starting
    ? '正在启动 AI 任务'
    : running
      ? 'AI 任务运行中'
      : foreignActive
        ? `其他范围任务运行中：${foreignActive.subject} · ${foreignActive.frame}`
        : !configured
          ? '请先配置并启用 AI 助手'
          : !subject || !series || !frame
            ? '请先选择对象、序列和帧'
            : taskBlockedReason
              ? `${taskBlockedReason}${
                  task === 'annotate_vertebra' && !allTargetsBlocked
                    ? '，请改选其他椎体'
                    : ''
                }`
              : noTrackTargets
                ? '后续没有可跟踪帧'
                : preflightError
                  ? `预检失败：${preflightError}`
                  : preflightLoading || preflightUnavailable
                    ? '正在预检后续帧'
                    : preflightNoPending
                      ? '目标帧没有待标注椎体'
                      : null;
  const taskOptions = [
    {
      value: 'annotate_vertebra',
      label: '标注单椎体',
      hint: '为指定椎体生成草稿',
    },
    {
      value: 'annotate_frame',
      label: '标注当前帧',
      hint: '定位整条腰椎并保存草稿',
    },
    ...(repeat
      ? []
      : [
          {
            value: 'track_frames',
            label: '批量跟踪后续帧',
            hint: '沿序列连续跟踪后续帧',
          },
        ]),
    {
      value: 'review',
      label: '复核当前帧',
      hint: '只读检查定位，不保存草稿',
    },
  ];
  const selectedTaskHint =
    taskOptions.find((option) => option.value === task)?.hint ?? '';

  const preflightTitle = validPreflight
    ? validPreflight.frames
        .map((item) => {
          if (item.pending.length > 0) {
            return `${item.frame}：${item.pending.join('、')}`;
          }
          if (item.reason === 'already_recorded') return `${item.frame}：跳过（已有记录）`;
          if (item.reason === 'no_template') return `${item.frame}：跳过（缺少模板）`;
          return `${item.frame}：跳过`;
        })
        .join('\n')
    : '';
  const trackTargetsText = preflightLoading
    ? '正在预检后续帧…'
    : preflightError
      ? `预检失败：${preflightError}`
      : preflightNoPending
        ? '目标帧没有待标注椎体'
        : validPreflight
          ? `请求 ${validPreflight.requested_frame_count} 帧 · 实际 ${validPreflight.frame_count} 帧${
              validPreflight.frame_count < validPreflight.requested_frame_count
                ? '（已到序列末尾）'
                : ''
            } · 待标注 ${validPreflight.total_pending}${
              validPreflight.skipped_frames > 0
                ? ` · 跳过 ${validPreflight.skipped_frames} 帧`
                : ''
            }`
          : noTrackTargets
            ? '后续没有可跟踪帧'
            : `目标 ${trackTargets.join('、')}`;
  const trackTargetsTitle = validPreflight
    ? [
        preflightTitle,
        validPreflight.frame_count < validPreflight.requested_frame_count
          ? `请求 ${validPreflight.requested_frame_count} 帧，实际只有 ${validPreflight.frame_count} 帧（已到序列末尾）`
          : '',
      ]
        .filter(Boolean)
        .join('\n')
    : preflightError
      ? `预检失败：${preflightError}`
      : noTrackTargets
        ? '后续没有可跟踪帧'
        : `目标 ${trackTargets.join('、')}`;

  const handleRun = () => {
    if (!subject || !series || !frame || disabledRun) return;
    void onStart({
      subject,
      series,
      frame,
      task,
      vertebra: task === 'annotate_vertebra' ? targetVertebra : undefined,
      repeat: repeat ?? undefined,
      frame_count: task === 'track_frames' ? Number(trackCount) : undefined,
    });
  };

  const foreignBanner = foreignActive ? (
    <div className="dialog-scope-banner agent-foreign-job">
      <span>
        其他范围任务运行中：{foreignActive.subject} · {foreignActive.frame}
        {foreignActive.repeat ? ` · 盲标 ${foreignActive.repeat}` : ''}
        {foreignPausePending ? ' · 暂停中…' : foreignPaused ? ' · 已暂停' : ''}
      </span>
      <AgentRunningControls
        small
        paused={foreignPaused}
        pausePending={foreignPausePending}
        cancelRequested={Boolean(foreignActive.cancel_requested)}
        onPause={onPause}
        onResume={onResume}
        onCancel={onCancel}
        onTakeover={onTakeover}
        stopLabel="停止"
        stopBusyLabel="停止中"
      />
    </div>
  ) : null;

  if (!configured) {
    const showActive = Boolean(job || foreignActive || running);
    return (
      <div className="agent-panel">
        <div className="agent-scroll">
          <div className="agent-empty">
            <div className="agent-empty-icon" aria-hidden="true">
              {configLoading ? <span className="spinner" /> : <Icon name="sparkles" size={22} />}
            </div>
            <div
              className="agent-empty-text"
              role="status"
              title={configError ?? undefined}
            >
              {configLoading
                ? '正在载入配置…'
                : configError
                  ? '无法读取 AI 助手配置'
                  : config && !config.enabled
                    ? 'AI 助手未启用'
                    : '请配置模型服务'}
            </div>
            {configLoading ? null : (
              <div className="agent-empty-actions">
                {configError ? (
                  <button type="button" className="btn btn-sm" onClick={onRetryConfig}>
                    <Icon name="refresh" size={13} />
                    重试
                  </button>
                ) : null}
                <button type="button" className="btn btn-primary btn-sm" onClick={onOpenSettings}>
                  <Icon name="settings" size={14} />
                  配置 AI 助手
                </button>
              </div>
            )}
          </div>
          {showActive ? (
            <div className="agent-controls">
              {foreignBanner}
              {foreignActive ? null : running ? (
                <AgentRunningControls
                  paused={activePaused}
                  pausePending={activePausePending}
                  cancelRequested={activeCancelRequested}
                  onPause={onPause}
                  onResume={onResume}
                  onCancel={onCancel}
                  onTakeover={onTakeover}
                  stopLabel="停止任务"
                  stopBusyLabel="停止中"
                />
              ) : null}
            </div>
          ) : null}
          {job ? (
            <JobView
              job={job}
              currentSubject={subject}
              currentFrame={frame}
              onViewFrame={onViewFrame}
              undone={Boolean(undoneJobId && job.id === undoneJobId)}
              canUndoJob={canUndoJob}
              starting={starting}
              busy={running || Boolean(foreignActive)}
              onJump={onJump}
              onUndoJob={onUndoJob}
              onRetryJob={onRetryJob}
              onOpenReviewQueue={onOpenReviewQueue}
              showProcess={showProcess}
              onToggleShowProcess={onToggleShowProcess}
              followAgent={followAgent}
              onToggleFollowAgent={onToggleFollowAgent}
              selectedStepSeq={selectedStepSeq}
              onSelectStepSeq={onSelectStepSeq}
              paused={paused ?? job.paused}
            />
          ) : null}
        </div>
      </div>
    );
  }

  return (
    <div className="agent-panel">
      <div className="agent-scroll">
        <div className="agent-head">
          <span
            className="chip chip-muted agent-model-chip"
            title={`${config?.base_url ?? ''} · ${config?.model ?? ''}`}
          >
            {config?.model || '未配置模型'}
          </span>
          {repeat ? <span className="chip chip-repeat">盲标 {repeat}</span> : null}
          <span className={`chip ${task === 'review' ? 'chip-muted' : 'chip-accent'}`}>
            {task === 'review' ? '只读' : '仅草稿'}
          </span>
        </div>

        <div className={`agent-controls${running ? ' is-running' : ''}`}>
          {foreignBanner}
          <Dropdown
            value={task}
            options={taskOptions}
            onChange={(value) => {
              setTask(value as AgentTask);
              if (!running) onClearJob();
            }}
            ariaLabel="AI 助手任务"
            title={selectedTaskHint}
            className="agent-task-dropdown"
            size="sm"
            disabled={running || starting}
          />
          {running ? (
            <AgentRunningControls
              paused={activePaused}
              pausePending={activePausePending}
              cancelRequested={activeCancelRequested}
              onPause={onPause}
              onResume={onResume}
              onCancel={onCancel}
              onTakeover={onTakeover}
              stopLabel="停止"
              stopBusyLabel="停止中"
            />
          ) : (
            <button
              type="button"
              className="btn btn-primary agent-run-btn"
              disabled={disabledRun}
              aria-describedby={
                taskBlockedReason
                  ? task === 'annotate_vertebra'
                    ? 'agent-target-status-card'
                    : 'agent-task-block-note'
                  : undefined
              }
              title={
                runDisabledReason ??
                (task === 'review'
                  ? '开始 AI 复核（只读，不保存草稿）'
                  : '开始 AI 任务（仅生成草稿）')
              }
              onClick={handleRun}
            >
              <Icon name="sparkles" size={14} />
              {starting ? '启动中' : '开始'}
            </button>
          )}
        </div>

        {task === 'annotate_frame' && frameAllRecorded ? (
          <div
            id="agent-task-block-note"
            className="agent-task-block-note"
            role="status"
          >
            {runDisabledReason ?? '本帧全部椎体已有记录，无待标注节段'}
          </div>
        ) : null}

        {task === 'annotate_vertebra' ? (
          <div className="agent-target">
            <div className="agent-target-head">
              <span className="field-label">目标椎体</span>
              <span
                className="agent-target-follow"
                title={
                  targetEdited
                    ? '已手动选择目标椎体；开始任务将使用所选目标'
                    : '当前跟随工具栏活动椎体；点击任意椎体可固定目标'
                }
              >
                {targetEdited ? '手动选择' : '跟随工具栏'}
              </span>
            </div>
            <div className="agent-target-grid" role="group" aria-label="目标椎体">
              {VERTEBRAE.map((level) => {
                const info = targetInfoByLevel[level];
                const active = level === targetVertebra;
                const blocked = Boolean(info.blockedReason);
                return (
                  <button
                    key={level}
                    type="button"
                    className={`agent-target-btn${active ? ' is-active' : ''}${
                      blocked ? ' is-blocked' : ''
                    }`}
                    aria-label={`目标椎体 ${level}：${info.statusLabel}，${info.templateLabel}${
                      info.blockedReason ? `，${info.blockedReason}` : ''
                    }`}
                    aria-disabled={blocked || undefined}
                    aria-pressed={active}
                    title={info.tooltip}
                    disabled={running || starting}
                    onClick={() => {
                      setTargetEdited(true);
                      setTargetVertebra(level);
                    }}
                  >
                    <span>{level}</span>
                    <span
                      className={`agent-target-dot is-${info.tone}`}
                      aria-hidden="true"
                    />
                  </button>
                );
              })}
            </div>
            <div
              id="agent-target-status-card"
              className={`agent-target-status is-${selectedTargetInfo.tone}${
                selectedTargetInfo.blockedReason ? ' is-blocked' : ''
              }`}
              role="status"
            >
              <div className="agent-target-status-line">
                <span
                  className={`agent-target-dot is-${selectedTargetInfo.tone}`}
                  aria-hidden="true"
                />
                <span className="agent-target-selected">{targetVertebra}</span>
                <span className="agent-target-state">
                  {selectedTargetInfo.statusLabel}
                </span>
                <span
                  className={`agent-target-template${
                    selectedTargetInfo.hasTemplate === false ? ' is-missing' : ''
                  }`}
                >
                  {selectedTargetInfo.templateLabel}
                </span>
              </div>
              <span className="agent-target-note" title={selectedTargetInfo.note}>
                {selectedTargetInfo.note}
              </span>
            </div>
          </div>
        ) : null}

        {task === 'track_frames' && !repeat ? (
          <>
            <div className="agent-track-row">
              <span className="field-label">后续帧数</span>
              <Dropdown
                value={trackCount}
                options={TRACK_COUNT_OPTIONS}
                onChange={setTrackCount}
                ariaLabel="跟踪后续帧数"
                className="agent-track-dropdown"
                size="sm"
                disabled={running || starting}
              />
            </div>
            <div
              className={`agent-track-targets ${
                noTrackTargets || preflightNoPending || preflightError ? 'is-empty' : ''
              }`}
              title={trackTargetsTitle}
            >
              <span className="agent-track-text">{trackTargetsText}</span>
              {preflightError ? (
                <button
                  type="button"
                  className="btn btn-xs agent-preflight-retry"
                  onClick={() => setPreflightRetryKey((value) => value + 1)}
                >
                  重试预检
                </button>
              ) : null}
            </div>
          </>
        ) : repeat ? (
          <div
            className="agent-track-targets agent-repeat-note"
            title="盲标模式下仅作用于当前副本，批量跟踪不可用"
          >
            <span className="agent-track-text">盲标副本：仅当前副本，不可批量跟踪</span>
          </div>
        ) : null}

        {error ? (
          <div className="dialog-error agent-error" role="alert" title={error}>
            {error}
          </div>
        ) : null}

        {pollError ? (
          <div className="dialog-error agent-error agent-poll-error" role="alert" title={pollError}>
            <span>{pollError}</span>
            <button type="button" className="btn btn-xs" onClick={onRetryPoll}>
              重试刷新
            </button>
          </div>
        ) : null}

        {job ? (
          <JobView
            job={job}
            currentSubject={subject}
            currentFrame={frame}
            onViewFrame={onViewFrame}
            undone={Boolean(undoneJobId && job.id === undoneJobId)}
            canUndoJob={canUndoJob}
            starting={starting}
            busy={running || Boolean(foreignActive)}
            onJump={onJump}
            onUndoJob={onUndoJob}
            onRetryJob={onRetryJob}
            onOpenReviewQueue={onOpenReviewQueue}
            showProcess={showProcess}
            onToggleShowProcess={onToggleShowProcess}
            followAgent={followAgent}
            onToggleFollowAgent={onToggleFollowAgent}
            selectedStepSeq={selectedStepSeq}
            onSelectStepSeq={onSelectStepSeq}
            paused={paused ?? job.paused}
          />
        ) : (
          <div className="agent-idle">
            <Icon name="sparkles" size={18} />
          </div>
        )}

        {!running && recentJobs.length >= 1 ? (
          <div className="agent-recent">
            <span className="section-label">最近运行</span>
            {recentJobs.slice(0, 4).map((item) => {
              const itemStatus = effectiveAgentStatus(item);
              return (
                <button
                  key={item.id}
                  type="button"
                  className={`agent-recent-row ${item.id === job?.id ? 'is-active' : ''}`}
                  title={`${item.subject} · ${item.series} · ${item.frame}${
                    item.repeat ? ` · 盲标 ${item.repeat}` : ''
                  }`}
                  onClick={() => onSelectJob(item)}
                >
                  <span className={`agent-status-dot is-${itemStatus}`} aria-hidden="true" />
                  <span className="agent-recent-title">
                    {taskShortLabel(item)} · {item.frame}
                  </span>
                  {item.repeat ? (
                    <span className="chip chip-repeat agent-recent-repeat">
                      盲标 {item.repeat}
                    </span>
                  ) : null}
                  <span className="agent-recent-status">
                    {itemStatus === 'running' && item.pause_pending
                      ? '暂停中…'
                      : itemStatus === 'running' && item.paused
                        ? '已暂停'
                        : agentStatusLabel(item, itemStatus)}
                  </span>
                </button>
              );
            })}
          </div>
        ) : null}
      </div>
    </div>
  );
}
