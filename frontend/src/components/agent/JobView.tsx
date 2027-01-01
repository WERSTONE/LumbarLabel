import { Fragment, type ReactNode } from 'react';
import type {
  AgentDraft,
  AgentJobSnapshot,
  AgentMissing,
  Vertebra,
} from '../../api/types';
import { dedupeAgentWarnings, effectiveAgentStatus } from '../../lib/agentRun';
import { MISSING_REASON_LABELS } from '../../state';
import { Icon } from '../Icons';
import { AgentPreviewPanel } from './AgentPreviewPanel';
import { AgentProcessTimeline } from './AgentProcessTimeline';
import {
  agentStatusLabel,
  draftMeta,
  formatJobMetrics,
  groupTrackResults,
  isRunning,
  readableAgentWarning,
} from './agentPanelUtils';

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

export function JobView({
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
