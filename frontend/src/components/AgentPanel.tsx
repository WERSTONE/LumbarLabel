import { useEffect, useState } from 'react';
import { fetchTrackPreflight, safeErrorMessage } from '../api/client';
import {
  VERTEBRAE,
  type AgentConfig,
  type AgentJobRequest,
  type AgentJobSnapshot,
  type AgentTask,
  type AgentTrackPreflight,
  type ContextResponse,
  type FrameInfo,
  type Vertebra,
} from '../api/types';
import { effectiveAgentStatus } from '../lib/agentRun';
import { Dropdown } from './Dropdown';
import { Icon } from './Icons';
import { AgentRunningControls } from './agent/AgentRunningControls';
import { JobView } from './agent/JobView';
import { TargetPicker, buildTargetInfoByLevel } from './agent/TargetPicker';
import {
  agentStatusLabel,
  isRunning,
  taskShortLabel,
} from './agent/agentPanelUtils';

export interface AgentPanelProps {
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
  const targetInfoByLevel = buildTargetInfoByLevel(frameContext, repeat);
  const selectedTargetInfo = targetInfoByLevel[targetVertebra];
  const allTargetsBlocked = VERTEBRAE.every(
    (level) => Boolean(targetInfoByLevel[level].blockedReason),
  );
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
          <TargetPicker
            targetVertebra={targetVertebra}
            targetEdited={targetEdited}
            targetInfoByLevel={targetInfoByLevel}
            selectedTargetInfo={selectedTargetInfo}
            running={running}
            starting={starting}
            onSelect={(level) => {
              setTargetEdited(true);
              setTargetVertebra(level);
            }}
          />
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
