import { useEffect, useState } from 'react';
import { buildAgentPreviewUrl, fetchTrackPreflight } from '../api/client';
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
  starting: boolean;
  error: string | null;
  onRetryConfig: () => void;
  onOpenSettings: () => void;
  onStart: (request: AgentJobRequest) => Promise<string | null>;
  onCancel: () => void;
  onJump: (job: AgentJobSnapshot, vertebra: Vertebra, frame?: string) => void;
  onUndoJob: () => void;
  canUndoJob: boolean;
  recentJobs: AgentJobSnapshot[];
  onSelectJob: (job: AgentJobSnapshot) => void;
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
  failed: '失败',
  cancelled: '已取消',
};

function isRunning(job: AgentJobSnapshot | null): boolean {
  return Boolean(job && (job.status === 'queued' || job.status === 'running'));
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
  onJump,
  onUndoJob,
}: {
  job: AgentJobSnapshot;
  currentSubject: string | null;
  canUndoJob: boolean;
  onJump: (job: AgentJobSnapshot, vertebra: Vertebra, frame?: string) => void;
  onUndoJob: () => void;
}) {
  const running = isRunning(job);
  const runningEvent = job.events.some((event) => event.status === 'running');
  const result = job.result;
  const counts = result.drafts.length + result.missing.length;
  const isTrack = job.task === 'track_frames';
  const trackGroups = isTrack ? groupTrackResults(job) : [];
  const showMessage =
    job.task === 'review' || (!counts && Boolean(result.message));
  const terminal =
    job.status === 'completed' || job.status === 'failed' || job.status === 'cancelled';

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
        <span className="agent-result-state">AI草稿</span>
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
        <span className="agent-result-state">缺失</span>
      </button>
    );
  };

  return (
    <section className="agent-job" aria-label="助手运行">
      <div className="agent-job-head">
        <span className={`agent-status is-${job.status}`}>
          <span className="agent-status-dot" aria-hidden="true" />
          {job.cancel_requested && running ? '停止中…' : STATUS_LABELS[job.status] ?? job.status}
        </span>
        <span className="agent-job-head-right">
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
          {job.events.map((event) => (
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
              <span className="agent-step-title">{event.title}</span>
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
            alt="助手渲染预览"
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
          {result.warnings.length > 0 ? (
            <span className="chip chip-yellow">提示 {result.warnings.length}</span>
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

      {terminal && result.warnings.length > 0 ? (
        <div className="agent-warnings">
          {result.warnings.map((warning, index) => (
            <div key={index} className="agent-warning" role="status">
              <Icon name="alert" size={12} />
              <span>{warning}</span>
            </div>
          ))}
        </div>
      ) : null}

      {terminal && result.history_recorded && canUndoJob ? (
        <button
          type="button"
          className="btn btn-sm agent-undo-btn"
          onClick={onUndoJob}
        >
          <Icon name="undo" size={13} />
          撤销本次运行
        </button>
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
  starting,
  error,
  onRetryConfig,
  onOpenSettings,
  onStart,
  onCancel,
  onJump,
  onUndoJob,
  canUndoJob,
  recentJobs,
  onSelectJob,
}: AgentPanelProps) {
  const [task, setTask] = useState<AgentTask>('annotate_vertebra');
  const [trackCount, setTrackCount] = useState('3');
  const [preflight, setPreflight] = useState<AgentTrackPreflight | null>(null);

  useEffect(() => {
    if (repeat && task === 'track_frames') setTask('annotate_vertebra');
  }, [repeat, task]);

  const configured = Boolean(config?.configured);
  const running = isRunning(job);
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
      return;
    }
    let cancelled = false;
    setPreflight(null);
    fetchTrackPreflight({
      subject,
      series,
      frame,
      frame_count: Number(trackCount),
    })
      .then((result) => {
        if (!cancelled) setPreflight(result);
      })
      .catch(() => {
        if (!cancelled) setPreflight(null);
      });
    return () => {
      cancelled = true;
    };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [task, trackCount, subject, series, frame, frames, repeat]);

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
  const disabledRun =
    starting ||
    running ||
    !configured ||
    !subject ||
    !series ||
    !frame ||
    noTrackTargets ||
    preflightNoPending;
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
  const trackTargetsText = preflightNoPending
    ? '目标帧没有待标注椎体'
    : validPreflight
      ? `目标 ${validPreflight.frame_count} 帧 · 待标注 ${validPreflight.total_pending}${
          validPreflight.skipped_frames > 0 ? ` · 跳过 ${validPreflight.skipped_frames}` : ''
        }`
      : noTrackTargets
        ? '后续没有可跟踪帧'
        : `目标 ${trackTargets.join('、')}`;
  const trackTargetsTitle = validPreflight
    ? preflightTitle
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
    return (
      <div className="agent-panel">
        <div className="agent-empty">
          <div className="agent-empty-icon" aria-hidden="true">
            <Icon name="sparkles" size={22} />
          </div>
          <div className="agent-empty-text">
            {configLoading
              ? '正在载入配置…'
              : configError
                ? '无法读取助手配置'
                : config && !config.enabled
                  ? '助手未启用'
                  : '请配置模型端点'}
          </div>
          {configError ? (
            <button type="button" className="btn btn-sm" onClick={onRetryConfig}>
              <Icon name="refresh" size={13} />
              重试
            </button>
          ) : null}
          {!configLoading ? (
            <button type="button" className="btn btn-primary" onClick={onOpenSettings}>
              <Icon name="settings" size={14} />
              配置助手
            </button>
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
          <Dropdown
            value={task}
            options={taskOptions}
            onChange={(value) => setTask(value as AgentTask)}
            ariaLabel="助手任务"
            className="agent-task-dropdown"
            size="sm"
            disabled={running || starting}
          />
          {running ? (
            <button
              type="button"
              className="btn agent-run-btn"
              disabled={Boolean(job?.cancel_requested)}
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
              className={`agent-track-targets ${noTrackTargets || preflightNoPending ? 'is-empty' : ''}`}
              title={trackTargetsTitle}
            >
              {trackTargetsText}
            </div>
          </>
        ) : null}

        {error ? (
          <div className="dialog-error agent-error" role="alert">
            {error}
          </div>
        ) : null}

        {job ? (
          <JobView
            job={job}
            currentSubject={subject}
            canUndoJob={canUndoJob}
            onJump={onJump}
            onUndoJob={onUndoJob}
          />
        ) : (
          <div className="agent-idle">
            <Icon name="sparkles" size={18} />
          </div>
        )}

        {!running && recentJobs.length > 1 ? (
          <div className="agent-recent">
            <span className="section-label">最近运行</span>
            {recentJobs
              .filter((item) => item.id !== job?.id)
              .slice(0, 4)
              .map((item) => (
                <button
                  key={item.id}
                  type="button"
                  className="agent-recent-row"
                  title={`${item.subject} · ${item.series} · ${item.frame}`}
                  onClick={() => onSelectJob(item)}
                >
                  <span className={`agent-status-dot is-${item.status}`} aria-hidden="true" />
                  <span className="agent-recent-title">
                    {taskShortLabel(item)} · {item.frame}
                  </span>
                  <span className="agent-recent-status">
                    {STATUS_LABELS[item.status] ?? item.status}
                  </span>
                </button>
              ))}
          </div>
        ) : null}
      </div>
    </div>
  );
}
