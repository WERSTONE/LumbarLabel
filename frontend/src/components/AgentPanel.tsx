import { useEffect, useState } from 'react';
import { buildAgentPreviewUrl, fetchTrackPreflight, safeErrorMessage } from '../api/client';
import type {
  AgentConfig,
  AgentDraft,
  AgentFrameSummary,
  AgentJobRequest,
  AgentJobSnapshot,
  AgentMissing,
  AgentTask,
  AgentTrackPreflight,
  FrameInfo,
  Vertebra,
} from '../api/types';
import { fmtSigned } from '../geometry';
import {
  dedupeAgentWarnings,
  effectiveAgentStatus,
  foldAgentEvents,
  isAgentRunning,
} from '../lib/agentRun';
import { MISSING_REASON_LABELS } from '../state';
import { Dropdown } from './Dropdown';
import { Icon } from './Icons';

interface AgentPanelProps {
  subject: string | null;
  series: string | null;
  frame: string | null;
  frames: FrameInfo[];
  repeat: string | null;
  vertebra: Vertebra;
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
  canUndoJob: boolean;
  recentJobs: AgentJobSnapshot[];
  onSelectJob: (job: AgentJobSnapshot) => void;
  onClearJob: () => void;
  onRetryJob?: (job: AgentJobSnapshot) => void;
  onOpenReviewQueue?: () => void;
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

function isRunning(job: AgentJobSnapshot | null): boolean {
  return isAgentRunning(job);
}

function taskShortLabel(job: AgentJobSnapshot): string {
  if (job.task === 'annotate_vertebra') return `标注 ${job.vertebra ?? ''}`.trim();
  if (job.task === 'annotate_frame') return '标注当前帧';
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
  canUndoJob,
  starting,
  busy,
  onJump,
  onUndoJob,
  onRetryJob,
  onOpenReviewQueue,
}: {
  job: AgentJobSnapshot;
  currentSubject: string | null;
  canUndoJob: boolean;
  starting: boolean;
  busy: boolean;
  onJump: (job: AgentJobSnapshot, vertebra: Vertebra, frame?: string) => void;
  onUndoJob: () => void;
  onRetryJob?: (job: AgentJobSnapshot) => void;
  onOpenReviewQueue?: () => void;
}) {
  const running = isRunning(job);
  const status = effectiveAgentStatus(job);
  const runningEvent = job.events.some((event) => event.status === 'running');
  const result = job.result;
  const warnings = dedupeAgentWarnings(result.warnings);
  const counts = result.drafts.length + result.missing.length;
  const isTrack = job.task === 'track_frames';
  const trackGroups = isTrack ? groupTrackResults(job) : [];
  const foldedEvents = foldAgentEvents(job.events);
  const showMessage =
    job.task === 'review' || (!counts && Boolean(result.message));
  const terminal = !running;
  const retryable =
    terminal &&
    (status === 'failed' || status === 'cancelled' || status === 'partial');
  const showRetry = retryable && Boolean(onRetryJob);
  const showReviewQueue =
    terminal && counts > 0 && Boolean(onOpenReviewQueue);
  const showUndo = terminal && result.history_recorded && canUndoJob;
  const showActions = showRetry || showReviewQueue || showUndo;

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
        <span className={`agent-status is-${status}`}>
          <span className="agent-status-dot" aria-hidden="true" />
          {job.cancel_requested && running ? '停止中…' : STATUS_LABELS[status] ?? status}
        </span>
        <span className="agent-job-head-right">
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
          {running ? (
            <span className="agent-step-count">
              {isTrack
                ? `跟踪 ${result.frames?.length ?? 0}/${job.frame_count ?? job.target_frames?.length ?? 0}`
                : `${job.step}/${job.max_steps}`}
            </span>
          ) : null}
        </span>
      </div>

      {job.events.length > 0 || running ? (
        <ol className="agent-steps" aria-live="polite">
          {foldedEvents.map(({ event, count }) => (
            <li
              key={event.seq}
              className={`agent-step-row is-${event.status}`}
            >
              <span className="agent-step-icon" aria-hidden="true">
                {event.status === 'running' ? (
                  <span className="spinner spinner-sm" />
                ) : event.status === 'error' ? (
                  <Icon name="alert" size={12} />
                ) : (
                  <Icon name="check" size={12} />
                )}
              </span>
              <span className="agent-step-title" title={event.title}>
                {event.title}
                {count > 1 ? <span className="agent-step-count-fold"> ×{count}</span> : null}
              </span>
              {event.detail ? (
                <span className="agent-step-detail" title={event.detail}>
                  {event.detail}
                </span>
              ) : null}
            </li>
          ))}
          {running && !runningEvent ? (
            <li className="agent-step-row is-running">
              <span className="agent-step-icon" aria-hidden="true">
                <span className="spinner spinner-sm" />
              </span>
              <span className="agent-step-title">分析中</span>
            </li>
          ) : null}
        </ol>
      ) : null}

      {job.has_preview ? (
        <div className="agent-preview">
          <img
            key={job.preview_version}
            src={buildAgentPreviewUrl(job.id, job.preview_version)}
            alt={job.repeat ? `盲标 ${job.repeat} · AI 预览图` : 'AI 预览图'}
            loading="lazy"
            decoding="async"
          />
        </div>
      ) : null}

      {job.error && terminal ? (
        <div className="dialog-error agent-error" role="alert">
          {job.error}
        </div>
      ) : null}

      {showMessage && result.message ? (
        <div className="agent-message">{result.message}</div>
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

      {terminal && isTrack && trackGroups.length > 0 ? (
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
      ) : terminal && !isTrack && counts > 0 ? (
        <div className="agent-results">
          {result.drafts.map((draft) =>
            renderDraftRow(draft, draft.frame !== job.frame),
          )}
          {result.missing.map((record) =>
            renderMissingRow(record, record.frame !== job.frame),
          )}
        </div>
      ) : null}

      {terminal && warnings.length > 0 ? (
        <div className="agent-warnings">
          {warnings.map((warning, index) => (
            <div key={index} className="agent-warning" role="status" title={warning}>
              <Icon name="alert" size={12} />
              <span>{warning}</span>
            </div>
          ))}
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
    </section>
  );
}

export function AgentPanel({
  subject,
  series,
  frame,
  frames,
  repeat,
  vertebra,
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
  canUndoJob,
  recentJobs,
  onSelectJob,
  onClearJob,
  onRetryJob,
  onOpenReviewQueue,
}: AgentPanelProps) {
  const [task, setTask] = useState<AgentTask>('annotate_vertebra');
  const [trackCount, setTrackCount] = useState('3');
  const [preflight, setPreflight] = useState<AgentTrackPreflight | null>(null);
  const [preflightLoading, setPreflightLoading] = useState(false);
  const [preflightError, setPreflightError] = useState<string | null>(null);
  const [preflightRetryKey, setPreflightRetryKey] = useState(0);

  useEffect(() => {
    if (repeat && task === 'track_frames') setTask('annotate_vertebra');
  }, [repeat, task]);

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
  const activeCancelRequested = Boolean(
    (activeSameScope ? activeJob : job)?.cancel_requested,
  );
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
    noTrackTargets ||
    preflightNoPending ||
    preflightUnavailable;
  const taskOptions = [
    { value: 'annotate_vertebra', label: `标注 ${vertebra}` },
    { value: 'annotate_frame', label: '标注当前帧' },
    ...(repeat ? [] : [{ value: 'track_frames', label: '批量跟踪后续帧' }]),
    { value: 'review', label: '复核当前帧' },
  ];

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
      vertebra: task === 'annotate_vertebra' ? vertebra : undefined,
      repeat: repeat ?? undefined,
      frame_count: task === 'track_frames' ? Number(trackCount) : undefined,
    });
  };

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
              {foreignActive ? (
                <div className="dialog-scope-banner agent-foreign-job">
                  <span>
                    其他范围任务运行中：{foreignActive.subject} · {foreignActive.frame}
                    {foreignActive.repeat ? ` · 盲标 ${foreignActive.repeat}` : ''}
                  </span>
                  <button
                    type="button"
                    className="btn btn-xs"
                    disabled={Boolean(foreignActive.cancel_requested)}
                    onClick={onCancel}
                  >
                    <Icon name="stop" size={12} />
                    {foreignActive.cancel_requested ? '停止中' : '停止'}
                  </button>
                </div>
              ) : running ? (
                <button
                  type="button"
                  className="btn agent-run-btn"
                  disabled={activeCancelRequested}
                  onClick={onCancel}
                >
                  <Icon name="stop" size={12} />
                  {activeCancelRequested ? '停止中' : '停止任务'}
                </button>
              ) : null}
            </div>
          ) : null}
          {job ? (
            <JobView
              job={job}
              currentSubject={subject}
              canUndoJob={canUndoJob}
              starting={starting}
              busy={running || Boolean(foreignActive)}
              onJump={onJump}
              onUndoJob={onUndoJob}
              onRetryJob={onRetryJob}
              onOpenReviewQueue={onOpenReviewQueue}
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

        <div className="agent-controls">
          {foreignActive ? (
            <div className="dialog-scope-banner agent-foreign-job">
              <span>
                其他范围任务运行中：{foreignActive.subject} · {foreignActive.frame}
                {foreignActive.repeat ? ` · 盲标 ${foreignActive.repeat}` : ''}
              </span>
              <button
                type="button"
                className="btn btn-xs"
                disabled={Boolean(foreignActive.cancel_requested)}
                onClick={onCancel}
              >
                <Icon name="stop" size={12} />
                {foreignActive.cancel_requested ? '停止中' : '停止'}
              </button>
            </div>
          ) : null}
          <Dropdown
            value={task}
            options={taskOptions}
            onChange={(value) => {
              setTask(value as AgentTask);
              if (!running) onClearJob();
            }}
            ariaLabel="AI 助手任务"
            className="agent-task-dropdown"
            size="sm"
            disabled={running || starting}
          />
          {running ? (
            <button
              type="button"
              className="btn agent-run-btn"
              disabled={Boolean(job?.cancel_requested) || activeCancelRequested}
              onClick={onCancel}
            >
              <Icon name="stop" size={12} />
              {job?.cancel_requested ? '停止中' : '停止'}
            </button>
          ) : (
            <button
              type="button"
              className="btn btn-primary agent-run-btn"
              disabled={disabledRun}
              title={
                noTrackTargets
                  ? '后续没有可跟踪帧'
                  : preflightNoPending
                    ? '目标帧没有待标注椎体'
                    : undefined
              }
              onClick={handleRun}
            >
              <Icon name="sparkles" size={14} />
              {starting ? '启动中' : '开始'}
            </button>
          )}
        </div>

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
            canUndoJob={canUndoJob}
            starting={starting}
            busy={running || Boolean(foreignActive)}
            onJump={onJump}
            onUndoJob={onUndoJob}
            onRetryJob={onRetryJob}
            onOpenReviewQueue={onOpenReviewQueue}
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
                    {STATUS_LABELS[itemStatus] ?? itemStatus}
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
