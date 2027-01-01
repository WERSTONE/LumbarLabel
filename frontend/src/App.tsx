import {
  lazy,
  Suspense,
  useCallback,
  useEffect,
  useMemo,
  useRef,
  useState,
  type CSSProperties,
} from 'react';
import {
  fetchReviewQueue,
  getApiBase,
  getApiConfigError,
  hasApiToken,
} from './api/client';
import {
  VERTEBRAE,
  type AgentJobRequest,
  type AgentJobSnapshot,
  type FrameStatus,
  type ReviewQueueItem,
  type Vertebra,
} from './api/types';
import { AgentLiveBar } from './components/AgentLiveBar';
import { AppDialogs } from './components/AppDialogs';
import { Canvas, type CanvasHandle } from './components/Canvas';
import { DataRootOnboarding } from './components/DataRootOnboarding';
import { EmptyCard } from './components/EmptyState';
import { Filmstrip } from './components/Filmstrip';
import { Icon } from './components/Icons';
import { Inspector } from './components/Inspector';
import { SelectionComposer } from './components/SelectionComposer';
import { Sidebar, type SidebarHandle } from './components/Sidebar';
import { Titlebar } from './components/Titlebar';
import { Toast } from './components/Toast';
import { Toolbar } from './components/Toolbar';
import { WorkbenchEdgeHandle } from './components/WorkbenchEdgeHandle';
import { frameDraftEntries, type DialogState } from './dialogs';
import { dedupeAgentWarnings, effectiveAgentStatus } from './lib/agentRun';
import {
  flashFromFinishedJob,
  resolveActiveAdjust,
  type AdjustFlash,
} from './lib/agentAdjust';
import {
  describeAgentAction,
  foldAgentGhosts,
  isLlmSource,
  latestActionEvent,
} from './lib/agentProcess';
import { preloadAgentPanel, scheduleIdlePreload } from './lib/dialogPreload';
import { buildCommandActions } from './lib/commandActions';
import { useAgent } from './hooks/useAgent';
import { useAppShortcuts } from './hooks/useAppShortcuts';
import { useAppState } from './hooks/useAppState';
import { useBackupStatus } from './hooks/useBackupStatus';
import { useRecentDataRoots } from './hooks/useRecentDataRoots';
import { useWorkbenchPanels } from './hooks/useWorkbenchPanels';
import { WORKBENCH_IDS, WORKBENCH_LIMITS } from './lib/workbenchLayout';

const AgentPanel = lazy(() =>
  import('./components/AgentPanel').then((module) => ({
    default: module.AgentPanel,
  })),
);

function AgentPanelFallback() {
  const [visible, setVisible] = useState(false);
  useEffect(() => {
    const timer = window.setTimeout(() => setVisible(true), 120);
    return () => window.clearTimeout(timer);
  }, []);
  return (
    <div className="agent-panel" aria-busy="true">
      {visible ? (
        <div className="dialog-loading" role="status" aria-label="正在载入 AI 助手">
          <span className="spinner spinner-sm" aria-hidden="true" />
        </div>
      ) : null}
    </div>
  );
}

const AGENT_SHOW_PROCESS_KEY = 'lumbarlabel.agent.showProcess';

function readStoredFlag(key: string, fallback: boolean): boolean {
  try {
    const value = window.localStorage.getItem(key);
    if (value === null) return fallback;
    return value !== '0' && value !== 'false';
  } catch {
    return fallback;
  }
}

export default function App() {
  const state = useAppState();
  const panels = useWorkbenchPanels();
  const showFilmstrip = Boolean(
    state.subject && state.series && state.frames.length > 0,
  );
  const shellStyle = useMemo<CSSProperties>(() => {
    const style: Record<string, string> = {};
    if (panels.sidebarWidth !== null) style['--sidebar-w'] = `${panels.sidebarWidth}px`;
    if (panels.inspectorWidth !== null) style['--inspector-w'] = `${panels.inspectorWidth}px`;
    if (showFilmstrip && panels.filmstripHeight !== null) {
      style['--filmstrip-h'] = `${panels.filmstripHeight}px`;
    }
    return style as CSSProperties;
  }, [
    panels.sidebarWidth,
    panels.inspectorWidth,
    panels.filmstripHeight,
    showFilmstrip,
  ]);
  const { recentRoots, recordRecentRoot } = useRecentDataRoots(state.dataRoot, state.phase);
  const { backupIssueCount, refreshBackupStatus, applyBackupStatus } =
    useBackupStatus(state.subject);
  const canvasRef = useRef<CanvasHandle>(null);
  const sidebarRef = useRef<SidebarHandle>(null);
  const [zoom, setZoom] = useState(1);
  const [dialog, setDialog] = useState<DialogState>(null);
  const [reviewTotal, setReviewTotal] = useState(0);
  const [undoneAgentJobId, setUndoneAgentJobId] = useState<string | null>(null);
  const [agentShowProcess, setAgentShowProcess] = useState(() =>
    readStoredFlag(AGENT_SHOW_PROCESS_KEY, true),
  );
  const [agentFollow, setAgentFollow] = useState(false);
  const [agentStepSeq, setAgentStepSeq] = useState<number | null>(null);
  const [agentPauseBusy, setAgentPauseBusy] = useState(false);
  const [agentResumeBusy, setAgentResumeBusy] = useState(false);
  const [adjustFlash, setAdjustFlash] = useState<AdjustFlash | null>(null);

  useEffect(() => {
    try {
      window.localStorage.setItem(AGENT_SHOW_PROCESS_KEY, agentShowProcess ? '1' : '0');
    } catch {
      // Storage may be unavailable in private mode / tests.
    }
  }, [agentShowProcess]);

  useEffect(() => {
    if (!adjustFlash) return;
    const timer = window.setTimeout(() => setAdjustFlash(null), 1500);
    return () => window.clearTimeout(timer);
  }, [adjustFlash]);

  useEffect(() => {
    setAdjustFlash(null);
  }, [state.subject, state.series, state.frame, state.activeRepeat]);

  useEffect(() => {
    if (state.phase !== 'ready') return;
    return scheduleIdlePreload();
  }, [state.phase]);

  const stateRef = useRef(state);
  stateRef.current = state;
  const dialogRef = useRef<DialogState>(dialog);
  dialogRef.current = dialog;
  const [inspectorTab, setInspectorTab] = useState<'annotate' | 'agent'>('annotate');

  useEffect(() => {
    // Entering or leaving a blind repeat always returns to the annotation view.
    setInspectorTab('annotate');
  }, [state.activeRepeat]);

  const handleAgentFinished = useCallback((finished: AgentJobSnapshot) => {
    const current = stateRef.current;
    const total = finished.result.drafts.length + finished.result.missing.length;
    const warnings = dedupeAgentWarnings(finished.result.warnings);
    const status = effectiveAgentStatus(finished);
    if (status === 'completed') {
      if (warnings.length > 0) {
        current.showToast(
          `AI 助手完成：${total} 条草稿，${warnings.length} 条提示`,
          total > 0 ? 'success' : 'info',
        );
      } else if (total > 0) {
        current.showToast(`AI 助手已生成 ${total} 条草稿`, 'success');
      } else {
        current.showToast('AI 助手已完成', 'success');
      }
    } else if (status === 'partial') {
      current.showToast(
        `AI 助手达到步骤上限：${total} 条草稿${warnings.length ? `，${warnings.length} 条提示` : ''}`,
        'info',
      );
    } else if (finished.status === 'cancelled') {
      current.showToast('AI 助手任务已取消', 'info');
    } else {
      current.showToast(`AI 助手失败：${finished.error ?? '未知错误'}`, 'error');
    }
    const flash = flashFromFinishedJob(finished);
    if (flash) setAdjustFlash(flash);
    const sameTarget =
      current.subject === finished.subject &&
      current.series === finished.series &&
      current.frame === finished.frame &&
      (current.activeRepeat ?? null) === (finished.repeat ?? null);
    if (sameTarget && !current.candidate && !current.templateDraft && !current.busy) {
      void current.reloadFrame(true);
    }
  }, []);

  const agent = useAgent({
    subject: state.subject,
    repeat: state.activeRepeat,
    onJobFinished: handleAgentFinished,
  });
  const agentRef = useRef(agent);
  agentRef.current = agent;

  useEffect(() => {
    setUndoneAgentJobId((currentJobId) =>
      currentJobId && agent.job?.id !== currentJobId ? null : currentJobId,
    );
  }, [agent.job?.id]);

  const redoCount = state.history.redo_count ?? 0;
  const prevRedoCountRef = useRef(redoCount);
  useEffect(() => {
    if (redoCount > prevRedoCountRef.current) {
      setUndoneAgentJobId(null);
    }
    prevRedoCountRef.current = redoCount;
  }, [redoCount]);
  const followJumpRef = useRef<string | null>(null);

  const agentRunning = Boolean(
    agent.job && (agent.job.status === 'queued' || agent.job.status === 'running'),
  );

  useEffect(() => {
    setAgentStepSeq(null);
  }, [agent.job?.id]);

  const agentGhosts = useMemo(() => {
    const job = agent.job;
    const subject = state.subject;
    const series = state.series;
    const frame = state.frame;
    if (!agentShowProcess) return [];
    if (!job || !subject || !series || !frame) return [];
    if (job.subject !== subject) return [];
    if ((job.repeat ?? null) !== (state.activeRepeat ?? null)) return [];
    const folded = foldAgentGhosts(job.events, agentStepSeq);
    const context = state.context;
    const detail =
      context &&
      context.subject === subject &&
      context.series === series &&
      context.frame === frame
        ? context.frame_detail
        : null;
    const replaying = agentStepSeq !== null;
    return folded.filter((ghost) => {
      if (ghost.frame !== frame) return false;
      if (ghost.series != null && ghost.series !== series) return false;
      if (replaying || !detail) return true;
      if (ghost.state === 'draft') {
        const measurement = detail.vertebrae?.[ghost.vertebra];
        if (measurement && isLlmSource(measurement.source)) {
          if (!ghost.transform) return false;
          if (measurement.transform) {
            const t = measurement.transform;
            if (
              Math.abs(t.cx - ghost.transform.cx) < 0.5 &&
              Math.abs(t.cy - ghost.transform.cy) < 0.5 &&
              Math.abs(t.lam - ghost.transform.lam) < 0.01 &&
              Math.abs(t.phi_deg - ghost.transform.phi_deg) < 0.2
            ) {
              return false;
            }
          } else {
            const [mx, my] = measurement.centroid;
            if (
              Math.abs(mx - ghost.transform.cx) < 0.5 &&
              Math.abs(my - ghost.transform.cy) < 0.5
            ) {
              return false;
            }
          }
        }
      }
      if (ghost.state === 'missing') {
        const record = detail.missing?.[ghost.vertebra];
        if (record && isLlmSource(record.source)) {
          return false;
        }
      }
      return true;
    });
  }, [
    agent.job,
    agentStepSeq,
    state.subject,
    state.series,
    state.frame,
    state.activeRepeat,
    state.context,
    agentShowProcess,
  ]);

  useEffect(() => {
    const job = agent.job;
    if (!agentFollow || !agentRunning || !job) {
      followJumpRef.current = null;
      return;
    }
    const current = stateRef.current;
    if (current.subject !== job.subject) return;
    if ((current.activeRepeat ?? null) !== (job.repeat ?? null)) return;
    if (current.candidate || current.templateDraft || current.busy) return;
    const latest = latestActionEvent(job.events);
    const data = latest?.data;
    const latestFrame =
      data && typeof data.frame === 'string' && data.frame.trim()
        ? data.frame.trim()
        : job.frame;
    const latestSeries =
      data && typeof data.series === 'string' && data.series.trim()
        ? data.series.trim()
        : job.series;
    if (!latestFrame) return;
    if (latestFrame === current.frame && latestSeries === current.series) {
      followJumpRef.current = null;
      return;
    }
    const key = `${job.id}:${latestSeries}:${latestFrame}`;
    if (followJumpRef.current === key) return;
    followJumpRef.current = key;
    void current.jumpToAgentResult({
      series: latestSeries,
      frame: latestFrame,
      repeat: job.repeat,
      vertebra: null,
    });
  }, [
    agentFollow,
    agentRunning,
    agent.job,
    state.subject,
    state.series,
    state.frame,
    state.activeRepeat,
    state.candidate,
    state.templateDraft,
    state.busy,
  ]);

  const liveAgentJob = (() => {
    const active = agent.activeJob;
    if (
      active &&
      active.subject === state.subject &&
      (active.status === 'queued' || active.status === 'running')
    ) {
      return active;
    }
    const job = agent.job;
    if (
      job &&
      job.subject === state.subject &&
      (job.status === 'queued' || job.status === 'running')
    ) {
      return job;
    }
    return null;
  })();
  const runningAgentJob = (() => {
    const active = agent.activeJob;
    if (
      active &&
      (active.status === 'queued' || active.status === 'running')
    ) {
      return active;
    }
    const job = agent.job;
    if (job && (job.status === 'queued' || job.status === 'running')) {
      return job;
    }
    return null;
  })();
  const resolvedActiveAdjust = resolveActiveAdjust(runningAgentJob, {
    subject: state.subject,
    series: state.series,
    frame: state.frame,
    repeat: state.activeRepeat ?? null,
  });
  const activeAdjust = agentStepSeq === null ? resolvedActiveAdjust : null;
  const visibleAdjustFlash =
    adjustFlash &&
    adjustFlash.subject === state.subject &&
    adjustFlash.series === state.series &&
    adjustFlash.frame === state.frame &&
    adjustFlash.repeat === (state.activeRepeat ?? null)
      ? adjustFlash
      : null;

  const liveAgentLatest = liveAgentJob
    ? latestActionEvent(liveAgentJob.events)
    : null;
  const liveAgentFrame = (() => {
    const latestFrame = liveAgentLatest?.data?.frame;
    if (typeof latestFrame === 'string' && latestFrame.trim()) {
      return latestFrame.trim();
    }
    return liveAgentJob?.frame ?? null;
  })();
  const liveAgentSeries = (() => {
    const latestSeries = liveAgentLatest?.data?.series;
    if (typeof latestSeries === 'string' && latestSeries.trim()) {
      return latestSeries.trim();
    }
    return liveAgentJob?.series ?? null;
  })();
  const agentPaused = Boolean(
    agent.job?.paused ||
      agent.activeJob?.paused ||
      agent.job?.pause_pending ||
      agent.activeJob?.pause_pending ||
      agentPauseBusy ||
      agentResumeBusy,
  );
  const liveAgentPausePending =
    Boolean(liveAgentJob?.pause_pending) || agentPauseBusy;
  const liveAgentPausedConfirmed =
    Boolean(liveAgentJob?.paused) &&
    liveAgentJob?.pause_pending !== true &&
    !agentPauseBusy;
  const liveAgentStatusLabel = !liveAgentJob
    ? ''
    : liveAgentJob.cancel_requested
      ? 'AI 停止中'
      : liveAgentPausePending
        ? 'AI 暂停中…'
        : liveAgentPausedConfirmed
          ? 'AI 已暂停'
          : 'AI 正在处理';
  const liveAgentProgress = (() => {
    if (!liveAgentJob) return '';
    if (liveAgentJob.task === 'track_frames') {
      const done = liveAgentJob.result.frames?.length ?? 0;
      const total =
        liveAgentJob.frame_count ?? liveAgentJob.target_frames?.length ?? 0;
      if (total > 0) return `跟踪 ${done}/${total} 帧`;
    }
    return `步骤 ${liveAgentJob.step}/${liveAgentJob.max_steps}`;
  })();
  const liveAgentAction = liveAgentLatest
    ? describeAgentAction(liveAgentLatest)
    : '准备中';
  const liveAgentSummary = liveAgentJob
    ? `${liveAgentProgress} · ${liveAgentAction}`
    : '';

  const handleLivePause = () => {
    if (agentPauseBusy) return;
    setAgentPauseBusy(true);
    void agentRef.current
      .pauseJob()
      .finally(() => setAgentPauseBusy(false));
  };
  const handleLiveResume = () => {
    if (agentResumeBusy) return;
    setAgentResumeBusy(true);
    void agentRef.current
      .resumeJob()
      .finally(() => setAgentResumeBusy(false));
  };

  const handleAgentViewFrame = useCallback(
    (job: AgentJobSnapshot, targetFrame: string, targetSeries: string) => {
      const current = stateRef.current;
      if (current.subject !== job.subject) {
        current.showToast('该任务属于其他对象，请先切换对象', 'info');
        return;
      }
      if (current.candidate || current.templateDraft) {
        current.showToast('请先完成或取消当前操作，再跳转', 'error');
        return;
      }
      setInspectorTab('annotate');
      void current.jumpToAgentResult({
        series: targetSeries,
        frame: targetFrame,
        repeat: job.repeat,
        vertebra: null,
      });
    },
    [],
  );

  const handleAgentTakeover = useCallback(async () => {
    const current = stateRef.current;
    const snapshot = agentRef.current;
    const targetJob = snapshot.activeJob ?? snapshot.job;
    const editing = Boolean(current.candidate || current.templateDraft);
    const wasBusy = Boolean(current.busy);
    const cancelError = await snapshot.cancelJob();
    if (cancelError) {
      current.showToast(`接管失败：${cancelError}`, 'error');
      return;
    }
    if (!targetJob || targetJob.subject !== current.subject) {
      current.showToast('已接管，AI 已停止', 'info');
      return;
    }
    if (editing || wasBusy) {
      current.showToast(
        editing
          ? '已接管，AI 已停止；请先完成或取消当前编辑'
          : '已接管，AI 已停止；请稍候',
        'info',
      );
      return;
    }
    const folded = foldAgentGhosts(targetJob.events, null);
    const sameFrame = folded.find((ghost) => ghost.frame === current.frame);
    const picked =
      sameFrame ??
      folded.find((ghost) => Boolean(ghost.transform)) ??
      folded[folded.length - 1];
    const targetFrame = picked?.frame ?? targetJob.frame;
    const targetSeries = picked?.series ?? targetJob.series;
    const rawVertebra = picked?.vertebra ?? targetJob.vertebra ?? null;
    const targetVertebra =
      rawVertebra && VERTEBRAE.includes(rawVertebra as Vertebra)
        ? (rawVertebra as Vertebra)
        : null;
    setInspectorTab('annotate');
    current.showToast('已接管，AI 已停止', 'info');
    void current.jumpToAgentResult({
      series: targetSeries,
      frame: targetFrame,
      repeat: targetJob.repeat,
      vertebra: targetVertebra,
    });
  }, []);

  const handleAgentJump = useCallback(
    (finished: AgentJobSnapshot, vertebra: Vertebra, frame?: string) => {
    const current = stateRef.current;
    if (current.subject !== finished.subject) {
      current.showToast('该结果属于其他对象，请先切换对象', 'info');
      return;
    }
    if (current.candidate || current.templateDraft) {
      current.showToast('请先完成或取消当前操作，再跳转', 'error');
      return;
    }
    setInspectorTab('annotate');
    void current.jumpToAgentResult({
      series: finished.series,
      frame: frame ?? finished.frame,
      vertebra,
      repeat: finished.repeat,
    });
  }, []);

  const handleAgentUndo = useCallback(() => {
    const current = stateRef.current;
    if (current.busy) return;
    const jobId = agentRef.current.job?.id ?? null;
    void current.undo().then((ok) => {
      if (ok && jobId) setUndoneAgentJobId(jobId);
    });
  }, []);

  const handleAdjustAnnotation = useCallback(
    async (request: AgentJobRequest): Promise<string | null> => {
      const current = stateRef.current;
      if (!current.subject || !current.series || !current.frame) {
        return '请先选择对象、序列和帧';
      }
      const vertebra = request.vertebra;
      if (!vertebra || !VERTEBRAE.includes(vertebra)) {
        return '无效的调整目标';
      }
      if (current.candidate || current.templateDraft) {
        return '请先完成或取消当前操作';
      }
      const measurement =
        current.context?.frame_detail?.vertebrae?.[vertebra] ?? null;
      if (
        current.selected !== vertebra ||
        !measurement ||
        measurement.review_state !== 'draft' ||
        !isLlmSource(measurement.source)
      ) {
        return '仅可调整当前选中的 AI 草稿';
      }
      return agentRef.current.startJob({
        subject: current.subject,
        series: current.series,
        frame: current.frame,
        task: 'adjust_annotation',
        vertebra,
        instruction: request.instruction,
        repeat: current.activeRepeat ?? undefined,
      });
    },
    [],
  );

  const refreshReviewTotal = useCallback(() => {
    const current = stateRef.current;
    const repeat = current.activeRepeat;
    void fetchReviewQueue({
      limit: 1,
      subject: repeat && current.subject ? current.subject : undefined,
      repeat: repeat ?? undefined,
    })
      .then((response) => {
        setReviewTotal(
          typeof response.total === 'number'
            ? response.total
            : response.count ?? response.items.length,
        );
      })
      .catch(() => undefined);
  }, []);

  useEffect(() => {
    if (state.phase !== 'ready') return;
    refreshReviewTotal();
  }, [
    state.phase,
    state.subject,
    state.activeRepeat,
    state.history.undo_count,
    state.history.redo_count,
    refreshReviewTotal,
  ]);

  const handleReviewJump = useCallback((item: ReviewQueueItem) => {
    const current = stateRef.current;
    setDialog(null);
    setInspectorTab('annotate');
    if (!VERTEBRAE.includes(item.vertebra as Vertebra)) return;
    void current.jumpToAgentResult({
      subject: item.subject ?? current.subject ?? undefined,
      series: item.series,
      frame: item.frame,
      vertebra: item.vertebra as Vertebra,
      repeat: current.activeRepeat ?? null,
    });
  }, []);

  const handleReviewChanged = useCallback((_item: ReviewQueueItem) => {
    const current = stateRef.current;
    if (!current.subject) return;
    void current.reloadFrame(true);
    refreshReviewTotal();
  }, [refreshReviewTotal]);

  const handleReviewNotify = useCallback(
    (message: string, tone: 'info' | 'success' | 'error') => {
      stateRef.current.showToast(message, tone);
    },
    [],
  );

  const handleSelectSeries = useCallback((nextSeries: string) => {
    const current = stateRef.current;
    if (current.activeRepeat && nextSeries !== current.series) {
      setDialog({ type: 'leaveRepeat', nextSeries });
      return;
    }
    current.selectSeries(nextSeries);
  }, []);

  const handleSelectSubject = useCallback((nextSubject: string) => {
    const current = stateRef.current;
    if (current.activeRepeat && nextSubject !== current.subject) {
      setDialog({ type: 'leaveRepeatSubject', nextSubject });
      return;
    }
    current.selectSubject(nextSubject);
  }, []);

  const requestMissing = useCallback(() => {
    const current = stateRef.current;
    if (current.candidate) {
      current.showToast('请先确认或按 Esc 取消当前操作，再标记缺失', 'error');
      return;
    }
    if (current.templateDraft) {
      current.showToast('请先保存或取消模板编辑，再修改可见性', 'error');
      return;
    }
    if (!current.context || !current.frame) return;
    setDialog({ type: 'missing', vertebra: current.vertebra });
  }, []);

  const requestDelete = useCallback(() => {
    const current = stateRef.current;
    if (current.candidate) {
      current.showToast('请先确认或按 Esc 取消当前操作，再删除', 'info');
      return;
    }
    if (current.templateDraft) {
      current.showToast('请先保存或取消模板编辑，再删除', 'info');
      return;
    }
    if (!current.selected) return;
    if (!current.selectedMeasurement && !current.selectedMissing) return;
    setDialog({ type: 'delete', vertebra: current.selected });
  }, []);

  const requestDeleteTemplate = useCallback(() => {
    const current = stateRef.current;
    if (current.activeRepeat) {
      current.showToast('盲标模式下不可修改共享模板，请先退出盲标', 'error');
      return;
    }
    if (current.candidate || current.templateDraft) {
      current.showToast('请先完成或取消当前操作，再删除模板', 'error');
      return;
    }
    const template = current.activeTemplate;
    if (!template) {
      current.showToast('当前椎体没有可删除的模板', 'info');
      return;
    }
    setDialog({
      type: 'deleteTemplate',
      vertebra: current.vertebra,
      sourceImage: template.source_image,
    });
  }, []);

  const requestConfirmCurrent = useCallback((advance = false) => {
    const current = stateRef.current;
    if (current.busy) return;
    const cand = current.candidate;
    if (cand) {
      if (cand.stage !== 'transform') {
        current.showToast('请先在画布上单击定位模板中心，再保存或确认', 'info');
        return;
      }
      const detail = current.context?.frame_detail;
      const existingConfirmed =
        detail?.vertebrae?.[cand.vertebra]?.review_state === 'confirmed' ||
        detail?.missing?.[cand.vertebra]?.review_state === 'confirmed';
      if (existingConfirmed) {
        setDialog({
          type: 'overwriteConfirm',
          action: 'confirmCurrent',
          vertebra: cand.vertebra,
          advance,
        });
        return;
      }
    }
    void current.confirmCurrent(advance);
  }, []);

  const requestFlip = useCallback(() => {
    const current = stateRef.current;
    if (current.candidate || current.templateDraft) {
      void current.flipAction();
      return;
    }
    const measurement = current.selectedMeasurement;
    if (measurement?.review_state === 'confirmed') {
      setDialog({
        type: 'overwriteConfirm',
        action: 'flip',
        vertebra: current.selected ?? current.vertebra,
      });
      return;
    }
    void current.flipAction();
  }, []);

  const requestExport = useCallback(() => {
    const current = stateRef.current;
    if (current.activeRepeat) {
      current.showToast('盲标模式下不可导出主标注，请先退出盲标', 'info');
      return;
    }
    setDialog({ type: 'export' });
  }, []);

  const requestConfirmFrame = useCallback(() => {
    const current = stateRef.current;
    if (!current.context) return;
    if (frameDraftEntries(current.context.frame_detail).length === 0) return;
    setDialog({ type: 'confirmFrame' });
  }, []);

  const requestBatch = useCallback(() => {
    const current = stateRef.current;
    if (current.candidate || current.templateDraft) {
      current.showToast('请先完成或取消当前操作，再批量应用', 'error');
      return;
    }
    if (!current.context) return;
    setDialog({ type: 'batch', vertebra: current.vertebra });
  }, []);

  const requestCarry = useCallback(() => {
    const current = stateRef.current;
    if (current.candidate || current.templateDraft) {
      current.showToast('请先完成或取消当前操作，再沿用上一帧', 'error');
      return;
    }
    if (!current.context) return;
    const detail = current.context.frame_detail;
    const hasRecords = Boolean(
      detail &&
        ((detail.vertebrae && Object.keys(detail.vertebrae).length > 0) ||
          (detail.missing && Object.keys(detail.missing).length > 0)),
    );
    if (!hasRecords) {
      void current.carryPrevious();
      return;
    }
    setDialog({ type: 'carry' });
  }, []);

  const requestBranches = useCallback(() => {
    const current = stateRef.current;
    if (current.candidate || current.templateDraft) {
      current.showToast('请先完成或取消当前操作，再管理分支', 'error');
      return;
    }
    if (!current.series) return;
    setDialog({ type: 'branches' });
  }, []);


  useAppShortcuts({
    stateRef,
    dialogRef,
    sidebarRef,
    canvasRef,
    setDialog,
    requestDelete,
    requestMissing,
    requestConfirmCurrent,
    requestFlip,
  });

  const contextText = (() => {
    if (state.phase === 'booting') return '正在载入…';
    if (state.phase === 'boot-error') return 'API 不可用';
    if (state.phase === 'empty') return '未找到对象';
    if (state.subject && state.series && state.frame) {
      return `${state.subject}  ·  ${state.series}  ·  ${state.frame}`;
    }
    if (state.subject) return state.subject;
    return 'LumbarLabel';
  })();

  const frameStatus: FrameStatus | null =
    state.context?.frame_status ??
    state.frames.find((item) => item.name === state.frame)?.status ??
    null;

  const buildCommands = useCallback(
    () =>
      buildCommandActions(stateRef.current, {
        selectSubject: handleSelectSubject,
        selectSeries: handleSelectSeries,
        openReviewQueue: () => {
          if (stateRef.current.subject) setDialog({ type: 'reviewQueue' });
        },
        openQc: () => {
          if (stateRef.current.subject) setDialog({ type: 'qc' });
        },
        openExport: requestExport,
        openRepeats: () => {
          if (stateRef.current.subject) setDialog({ type: 'repeats' });
        },
        openBackup: () => {
          if (stateRef.current.subject) setDialog({ type: 'backup' });
        },
        openTemplateImport: () => {
          if (stateRef.current.subject) setDialog({ type: 'templateImport' });
        },
        openTemplateLibrary: () => {
          if (stateRef.current.subject && !stateRef.current.activeRepeat) {
            setDialog({ type: 'templateImport', initialMode: 'library' });
          }
        },
        openCurves: () => {
          if (stateRef.current.subject && stateRef.current.series) {
            setDialog({ type: 'curves' });
          }
        },
        openHistory: () => {
          if (stateRef.current.subject) setDialog({ type: 'history' });
        },
        openMcpConfig: () => setDialog({ type: 'mcpConfig' }),
        openSettings: () => setDialog({ type: 'settings' }),
        openShortcuts: () => setDialog({ type: 'shortcuts' }),
      }),
    [handleSelectSeries, handleSelectSubject, requestExport],
  );

  const overlays = (
    <>
      <Toast toast={state.toast} onDismiss={state.dismissToast} />
      <AppDialogs
        dialog={dialog}
        setDialog={setDialog}
        state={state}
        stateRef={stateRef}
        agent={agent}
        onReviewJump={handleReviewJump}
        onReviewChanged={handleReviewChanged}
        onReviewNotify={handleReviewNotify}
        onBackupChanged={refreshBackupStatus}
        onBackupStatus={applyBackupStatus}
        buildCommands={buildCommands}
      />
    </>
  );

  if (state.phase === 'booting') {
    return (
      <>
        <div className="app-shell app-shell-message">
          <Titlebar contextText={contextText} />
          <div className="message-area">
            <EmptyCard
              icon="folder"
              title="正在载入数据…"
              message="正在初始化本地连接并扫描对象目录。"
              loading
            />
          </div>
        </div>
        {overlays}
      </>
    );
  }

  if (state.phase === 'boot-error') {
    const unauthorized = state.bootErrorStatus === 401;
    const badDataRoot =
      !unauthorized &&
      state.bootErrorStatus !== null &&
      state.bootErrorStatus >= 400 &&
      state.bootErrorStatus < 500;
    const apiBase = getApiBase();
    const tokenLoaded = hasApiToken();
    const configError = getApiConfigError();
    return (
      <>
        <div className="app-shell app-shell-message">
          <Titlebar contextText={contextText} />
          <div className="message-area">
            <EmptyCard
              icon={unauthorized ? 'lock' : 'alert'}
            title={
              unauthorized
                ? 'API 认证失败'
                : badDataRoot
                  ? '无法读取数据目录'
                  : '无法连接本地服务'
            }
            message={
              unauthorized
                ? state.bootError ?? '本地 API 拒绝了请求：token 缺失或无效。'
                : state.bootError ?? '请求 /api/subjects 失败。'
            }
            hint={
              <div className="empty-hint-block">
                <div className="boot-meta-row">
                  <span>接口地址</span>
                  <code>{apiBase}</code>
                  <span className={`auth-pill ${tokenLoaded ? 'is-ok' : 'is-warn'}`}>
                    {tokenLoaded ? 'Token 已加载' : '未加载 Token'}
                  </span>
                </div>
                {unauthorized ? (
                  <div>
                    本地 API 已启用每次启动的访问 token。请从 LumbarLabel 桌面应用启动；
                    浏览器开发模式请连接未启用 token 的本地 API，或确认 Tauri 配置的端口与 token。
                  </div>
                ) : (
                  <div>
                    请在项目根目录启动本地 Rust API（或运行 run-web 脚本）：
                    <code className="code-block">
                      cargo run --manifest-path backend/Cargo.toml -p lumbarlabel-api --
                      --host 127.0.0.1 --port 8765 --data-root &lt;数据目录&gt;
                    </code>
                  </div>
                )}
                {configError ? (
                  <div className="boot-config-error">
                    本地 API 配置获取失败，已回退默认地址：{configError}
                  </div>
                ) : null}
              </div>
            }
            actions={
              <button
                type="button"
                className="btn btn-primary"
                onClick={() => void state.initialize()}
              >
                <Icon name="refresh" size={15} /> 重试连接
              </button>
            }
          />
        </div>
        </div>
        {overlays}
      </>
    );
  }

  if (state.phase === 'empty') {
    return (
      <>
        <div className="app-shell app-shell-message">
          <Titlebar contextText={contextText} />
          <div className="message-area">
            <DataRootOnboarding
              dataRoot={state.dataRoot}
              recentRoots={recentRoots}
              onChangeDataRoot={state.changeDataRoot}
              onRefresh={state.initialize}
              onRecordRecentRoot={recordRecentRoot}
              showToast={state.showToast}
            />
          </div>
        </div>
        {overlays}
      </>
    );
  }

  const hasFrame = Boolean(state.subject && state.series && state.frame);
  const candidateActive = Boolean(state.candidate);
  const templateDraft = state.templateDraft;
  const templateActive = Boolean(templateDraft);
  const selectedDraft = Boolean(
    state.selectedMeasurement?.review_state === 'draft' ||
      state.selectedMissing?.review_state === 'draft',
  );
  const busy = Boolean(state.busy);
  const canPlaceTemplate = Boolean(
    hasFrame && state.activeTemplate && !candidateActive && !templateActive && !busy,
  );
  const candidateReady = state.candidate?.stage === 'transform';
  const candidateConfirmed = Boolean(
    state.candidate &&
      (state.context?.frame_detail?.vertebrae?.[state.candidate.vertebra]
        ?.review_state === 'confirmed' ||
        state.context?.frame_detail?.missing?.[state.candidate.vertebra]
          ?.review_state === 'confirmed'),
  );
  const canSaveDraft = candidateReady && !busy && !candidateConfirmed;
  const saveDraftDisabledReason = candidateConfirmed
    ? '该椎体已有已确认记录，不能保存为草稿；请使用“确认”覆盖并确认，或先取消编辑。'
    : undefined;
  const canConfirmAny =
    !busy && Boolean(candidateReady || (!state.candidate && selectedDraft));
  const canConfirmFrame =
    !busy && !candidateActive && !templateActive && state.stats.drafts > 0;
  const canDelete =
    !busy &&
    !candidateActive &&
    !templateActive &&
    Boolean(state.selectedMeasurement || state.selectedMissing);
  const canMissing =
    !busy && !candidateActive && !templateActive && Boolean(state.context);
  const canEdit =
    !busy && !candidateActive && !templateActive && Boolean(state.selectedMeasurement);
  const canFlip =
    !busy &&
    Boolean(
      state.candidate ||
        templateDraft ||
        (state.selectedMeasurement &&
          (state.selectedMeasurement.direction_status == null ||
            state.selectedMeasurement.direction_status === 'measured')),
    );
  const canSaveTemplate = Boolean(
    templateDraft &&
      templateDraft.closed &&
      templateDraft.stage === 'ready' &&
      templateDraft.arcStart !== null &&
      templateDraft.arcEnd !== null &&
      templateDraft.arcStart !== templateDraft.arcEnd,
  );
  const canToggleArcLong = Boolean(
    templateDraft &&
      templateDraft.arcStart !== null &&
      templateDraft.arcEnd !== null,
  );
  const workflowLocked = busy || candidateActive || templateActive;
  const canBatch = !workflowLocked && hasFrame && Boolean(state.context);
  const canCarry = !workflowLocked && hasFrame && Boolean(state.context);
  const canUndoAgent = Boolean(
    agent.job &&
      agent.job.result.history_recorded &&
      agent.job.result.history_label &&
      state.history.undo_label === agent.job.result.history_label &&
      !workflowLocked,
  );

  return (
    <>
    <div
      className={`app-shell${showFilmstrip && panels.filmstripCollapsed ? ' is-filmstrip-collapsed' : ''}`}
      style={shellStyle}
    >
      <Titlebar
        contextText={contextText}
        status={frameStatus}
        repeatActive={state.activeRepeat}
        canUndo={Boolean(state.history.can_undo) && !workflowLocked}
        canRedo={Boolean(state.history.can_redo) && !workflowLocked}
        undoLabel={state.history.undo_label}
        redoLabel={state.history.redo_label}
        onUndo={() => void state.undo()}
        onRedo={() => void state.redo()}
        onOpenShortcuts={() => setDialog({ type: 'shortcuts' })}
        onOpenSettings={() => setDialog({ type: 'settings' })}
        onOpenRepeats={() => setDialog({ type: 'repeats' })}
        reviewCount={reviewTotal}
        onOpenReviewQueue={() => {
          if (stateRef.current.subject) setDialog({ type: 'reviewQueue' });
        }}
        onOpenBackup={() => setDialog({ type: 'backup' })}
        backupIssueCount={backupIssueCount}
        onOpenCurves={() => {
          if (stateRef.current.subject && stateRef.current.series) {
            setDialog({ type: 'curves' });
          }
        }}
        onOpenHistory={() => {
          if (stateRef.current.subject) setDialog({ type: 'history' });
        }}
        onOpenQc={() => setDialog({ type: 'qc' })}
        onOpenExport={requestExport}
        exportDisabled={Boolean(state.activeRepeat)}
        exportDisabledReason="盲标模式下不可导出主标注，请先退出盲标"
      />
      <Toolbar
        hasFrame={hasFrame}
        vertebra={state.vertebra}
        onSelectVertebra={state.selectVertebra}
        templateSet={state.templateSet}
        recordedSet={state.recordedSet}
        candidateActive={candidateActive || templateActive}
        candidateVertebra={state.candidate?.vertebra ?? templateDraft?.vertebra ?? null}
        templateDraft={templateDraft}
        hasTemplate={Boolean(state.activeTemplate)}
        canSaveTemplate={canSaveTemplate}
        canToggleArcLong={canToggleArcLong}
        canSaveDraft={canSaveDraft}
        saveDraftDisabledReason={saveDraftDisabledReason}
        canConfirm={canConfirmAny}
        canDelete={canDelete}
        canMissing={canMissing}
        canFlip={canFlip}
        busy={state.busy}
        onPlaceTemplate={state.enterPlacement}
        onNewTemplate={() => state.startNewTemplate()}
        onSaveTemplate={() => void state.saveTemplateDraft()}
        onCancelDraft={() => state.cancelTemplateDraft(true)}
        onToggleArcLong={state.toggleDraftArcLong}
        onCancelCandidate={() => state.cancelCandidate(true)}
        onFlip={requestFlip}
        invert={state.invert}
        overlay={state.overlay}
        crosshair={state.crosshair}
        onionSkin={state.onionSkin}
        labelMode={state.labelMode}
        imageMode={state.imageMode}
        onToggleInvert={state.toggleInvert}
        onToggleOverlay={state.toggleOverlay}
        onToggleCrosshair={state.toggleCrosshair}
        onToggleOnionSkin={state.toggleOnionSkin}
        onLabelModeChange={state.setLabelMode}
        onImageModeChange={state.setImageMode}
        zoom={zoom}
        onZoomIn={() => canvasRef.current?.zoomBy(1.18)}
        onZoomOut={() => canvasRef.current?.zoomBy(1 / 1.18)}
        onFit={() => canvasRef.current?.fit()}
        onActualSize={() => canvasRef.current?.actualSize()}
        onSaveDraft={() => void state.saveDraft()}
        onConfirm={() => requestConfirmCurrent(false)}
        onDelete={requestDelete}
        onMissing={requestMissing}
        repeatId={state.activeRepeat}
      />

      <div
        className={`workspace${panels.sidebarCollapsed ? ' is-sidebar-collapsed' : ''}${
          panels.inspectorCollapsed ? ' is-inspector-collapsed' : ''
        }`}
      >
        <div
          id={WORKBENCH_IDS.sidebar}
          className="workbench-pane workbench-pane-sidebar"
          inert={panels.sidebarCollapsed || undefined}
          aria-hidden={panels.sidebarCollapsed || undefined}
        >
          <Sidebar
            ref={sidebarRef}
            subjects={state.subjects}
            subject={state.subject}
            onSelectSubject={handleSelectSubject}
            seriesList={state.seriesList}
            series={state.series}
            onSelectSeries={handleSelectSeries}
            frames={state.frames}
            currentFrame={state.frame}
            onSelectFrame={state.selectFrame}
            loadingSubjects={state.loadingSubjects}
            loadingFrames={state.framesLoading}
            framesError={state.framesError}
            onRetryFrames={state.retryFrames}
          />
        </div>

        <WorkbenchEdgeHandle
          id={WORKBENCH_IDS.sidebarHandle}
          edge="left"
          panel="sidebar"
          controlsId={WORKBENCH_IDS.sidebar}
          collapsed={panels.sidebarCollapsed}
          size={panels.sidebarSize}
          customSize={panels.sidebarWidth}
          min={WORKBENCH_LIMITS.sidebar.min}
          max={WORKBENCH_LIMITS.sidebar.max}
          label="调整左侧栏宽度，点击收起或展开"
          tooltip={
            panels.sidebarCollapsed
              ? '点击或向内拖拽展开左侧栏'
              : '拖拽调整左侧栏宽度，点击收起'
          }
          onPreviewSize={(size, sizeOptions) => panels.setPanelSize('sidebar', size, sizeOptions)}
          onCommitSize={(size) => panels.setPanelSize('sidebar', size)}
          onSetCustomSize={(size) =>
            panels.setPanelSize('sidebar', size, { allowCollapseRange: true })
          }
          onSetCollapsed={(collapsed) => panels.setPanelCollapsed('sidebar', collapsed)}
        />

        <main className="canvas-panel">
          <Canvas
            ref={canvasRef}
            context={state.context}
            subject={state.subject}
            series={state.series}
            frame={state.frame}
            selected={state.selected}
            overlay={state.overlay}
            invert={state.invert}
            crosshair={state.crosshair}
            onionSkin={state.onionSkin}
            labelMode={state.labelMode}
            imageMode={state.imageMode}
            candidate={state.candidate}
            templateDraft={templateDraft}
            agentGhosts={agentGhosts}
            agentReplay={agentStepSeq !== null}
            selectionComposer={
              state.selected &&
              state.selectedMeasurement &&
              !candidateActive &&
              !templateActive &&
              state.subject &&
              state.series &&
              state.frame ? (
                <SelectionComposer
                  key={`${state.subject}:${state.series}:${state.frame}:${
                    state.activeRepeat ?? ''
                  }:${state.selected}`}
                  subject={state.subject}
                  series={state.series}
                  frame={state.frame}
                  activeRepeat={state.activeRepeat}
                  vertebra={state.selected}
                  measurement={state.selectedMeasurement}
                  runningJob={runningAgentJob}
                  starting={agent.starting}
                  onSend={handleAdjustAnnotation}
                />
              ) : null
            }
            adjustHighlight={activeAdjust}
            adjustFlash={visibleAdjustFlash}
            activeRepeat={state.activeRepeat}
            imageNonce={state.imageNonce}
            contextLoading={state.contextLoading}
            contextError={state.contextError}
            onRetryContext={state.retryContext}
            onSelect={(vertebra) => {
              if (vertebra) state.selectMeasurement(vertebra);
              else state.clearSelection();
            }}
            onEdit={(vertebra) => state.editSelected(vertebra)}
            onCandidateTransform={state.updateCandidateTransform}
            onCandidateStage={state.updateCandidateStage}
            onZoomChange={setZoom}
            onDraftAddPoint={state.addDraftPoint}
            onDraftCloseContour={state.closeDraftContour}
            onDraftDragVertex={state.dragDraftVertex}
            onDraftInsertVertex={state.insertDraftVertex}
            onDraftDeleteVertex={state.deleteDraftVertex}
            onDraftPickArcVertex={state.pickDraftArcVertex}
          />
          {liveAgentJob ? (
            <AgentLiveBar
              statusLabel={liveAgentStatusLabel}
              paused={liveAgentPausedConfirmed}
              pausing={liveAgentPausePending}
              frame={liveAgentFrame}
              summary={liveAgentSummary}
              canViewFrame={Boolean(
                liveAgentFrame &&
                  (liveAgentFrame !== state.frame ||
                    (liveAgentSeries != null && liveAgentSeries !== state.series)),
              )}
              onViewFrame={() => {
                if (!liveAgentFrame) return;
                handleAgentViewFrame(
                  liveAgentJob,
                  liveAgentFrame,
                  liveAgentSeries ?? liveAgentJob.series,
                );
              }}
              onPause={handleLivePause}
              onResume={handleLiveResume}
              pauseDisabled={
                liveAgentPausedConfirmed
                  ? agentResumeBusy
                  : liveAgentJob.cancel_requested ||
                    liveAgentPausePending ||
                    agentPauseBusy
              }
              pausePending={liveAgentPausePending}
              onTakeover={() => void handleAgentTakeover()}
            />
          ) : null}
        </main>

        <WorkbenchEdgeHandle
          id={WORKBENCH_IDS.inspectorHandle}
          edge="right"
          panel="inspector"
          controlsId={WORKBENCH_IDS.inspector}
          collapsed={panels.inspectorCollapsed}
          size={panels.inspectorSize}
          customSize={panels.inspectorWidth}
          min={WORKBENCH_LIMITS.inspector.min}
          max={WORKBENCH_LIMITS.inspector.max}
          label="调整检查器宽度，点击收起或展开"
          tooltip={
            panels.inspectorCollapsed
              ? '点击或向内拖拽展开检查器'
              : '拖拽调整检查器宽度，点击收起'
          }
          onPreviewSize={(size, sizeOptions) =>
            panels.setPanelSize('inspector', size, sizeOptions)
          }
          onCommitSize={(size) => panels.setPanelSize('inspector', size)}
          onSetCustomSize={(size) =>
            panels.setPanelSize('inspector', size, { allowCollapseRange: true })
          }
          onSetCollapsed={(collapsed) => panels.setPanelCollapsed('inspector', collapsed)}
        />

        <div
          id={WORKBENCH_IDS.inspector}
          className="inspector-shell workbench-pane workbench-pane-inspector"
          inert={panels.inspectorCollapsed || undefined}
          aria-hidden={panels.inspectorCollapsed || undefined}
        >
          <div className="inspector-tabs" role="tablist" aria-label="检查器视图">
            <button
              type="button"
              role="tab"
              aria-selected={inspectorTab === 'annotate'}
              className={`inspector-tab ${inspectorTab === 'annotate' ? 'is-active' : ''}`}
              onClick={() => setInspectorTab('annotate')}
            >
              标注
            </button>
            <button
              type="button"
              role="tab"
              aria-selected={inspectorTab === 'agent'}
              className={`inspector-tab ${inspectorTab === 'agent' ? 'is-active' : ''}`}
              onClick={() => {
                setInspectorTab('agent');
                void preloadAgentPanel();
              }}
            >
              AI 助手
              {agentRunning ? (
                <span
                  className={`inspector-tab-dot is-running${agentPaused ? ' is-paused' : ''}`}
                  aria-hidden="true"
                />
              ) : null}
            </button>
          </div>
          {inspectorTab === 'annotate' ? (
          <Inspector
            context={state.context}
            vertebra={state.vertebra}
            selected={state.selected}
            candidate={state.candidate}
            activeTemplate={state.activeTemplate}
            variants={state.activeVariants}
            templateChoices={state.templateChoices}
            templateChoice={state.templateChoices[state.vertebra] ?? null}
            frameStats={state.stats}
            canPlaceTemplate={canPlaceTemplate}
            canSaveDraft={canSaveDraft}
            saveDraftDisabledReason={saveDraftDisabledReason}
            canConfirm={canConfirmAny}
            canConfirmFrame={canConfirmFrame}
            canDelete={canDelete}
            canMissing={canMissing}
            canEdit={canEdit}
            canFlip={canFlip}
            busy={state.busy}
            guidance={state.guidance}
            onApplyGuidance={state.applyGuidance}
            onDismissGuidance={state.dismissGuidance}
            onSelectMeasurement={state.selectMeasurement}
            onSelectVariant={state.selectTemplateVariant}
            onPlaceTemplate={state.enterPlacement}
            onEditSelected={() => state.editSelected()}
            onFlip={requestFlip}
            onSaveDraft={() => void state.saveDraft()}
            onConfirm={() => requestConfirmCurrent(false)}
            onConfirmFrame={requestConfirmFrame}
            onDelete={requestDelete}
            onMissing={requestMissing}
            templateDraft={templateDraft}
            templateDraftGeometry={state.templateDraftGeometry}
            onNewTemplate={() => state.startNewTemplate()}
            onEditTemplate={() => void state.editActiveTemplate()}
            onDeleteTemplate={requestDeleteTemplate}
            onImportTemplate={() => setDialog({ type: 'templateImport' })}
            onOpenTemplateLibrary={() => {
              if (stateRef.current.activeRepeat) return;
              setDialog({ type: 'templateImport', initialMode: 'library' });
            }}
            onToggleDraftArc={state.toggleDraftArcLong}
            onRewindDraft={state.rewindDraftToEndplate}
            onSaveTemplate={() => void state.saveTemplateDraft()}
            onCancelDraft={() => state.cancelTemplateDraft(true)}
            canSaveTemplate={canSaveTemplate}
            canBatch={canBatch}
            canCarry={canCarry}
            onBatchApply={requestBatch}
            onCarryPrevious={requestCarry}
            repeatId={state.activeRepeat}
          />
          ) : (
            <Suspense fallback={<AgentPanelFallback />}>
              <AgentPanel
                subject={state.subject}
                series={state.series}
                frame={state.frame}
                frames={state.frames}
                repeat={state.activeRepeat}
                vertebra={state.vertebra}
                context={state.context}
                config={agent.config}
                configLoading={agent.configLoading}
                configError={agent.configError}
                job={agent.job}
                activeJob={agent.activeJob}
                starting={agent.starting}
                error={agent.startError}
                pollError={agent.pollError}
                onRetryPoll={agent.retryPoll}
                onRetryConfig={() => void agent.loadConfig()}
                onOpenSettings={() => setDialog({ type: 'settings' })}
                onStart={agent.startJob}
                onCancel={() => void agent.cancelJob()}
                onJump={handleAgentJump}
                onUndoJob={handleAgentUndo}
                undoneJobId={undoneAgentJobId}
                canUndoJob={canUndoAgent}
                recentJobs={agent.recentJobs}
                onSelectJob={agent.selectJob}
                onClearJob={agent.clearJob}
                onRetryJob={(job) => void agent.retryJob(job.id)}
                onViewFrame={(job) =>
                  handleAgentViewFrame(job, job.frame, job.series)
                }
                onOpenReviewQueue={() => {
                  if (stateRef.current.subject) setDialog({ type: 'reviewQueue' });
                }}
                showProcess={agentShowProcess}
                onToggleShowProcess={setAgentShowProcess}
                followAgent={agentFollow}
                onToggleFollowAgent={setAgentFollow}
                selectedStepSeq={agentStepSeq}
                onSelectStepSeq={setAgentStepSeq}
                onPause={() => agent.pauseJob()}
                onResume={() => agent.resumeJob()}
                onTakeover={() => handleAgentTakeover()}
              />
            </Suspense>
          )}
        </div>
      </div>

      {state.subject && state.series && state.frames.length > 0 ? (
        <div
          className={`filmstrip-region${panels.filmstripCollapsed ? ' is-collapsed' : ''}`}
        >
          <WorkbenchEdgeHandle
            id={WORKBENCH_IDS.filmstripHandle}
            edge="bottom"
            panel="filmstrip"
            controlsId={WORKBENCH_IDS.filmstrip}
            collapsed={panels.filmstripCollapsed}
            size={panels.filmstripSize}
            customSize={panels.filmstripHeight}
            min={WORKBENCH_LIMITS.filmstrip.min}
            max={WORKBENCH_LIMITS.filmstrip.max}
            label="调整帧序列高度，点击收起或展开"
            tooltip={
              panels.filmstripCollapsed
                ? '点击或向内拖拽展开帧序列'
                : '拖拽调整帧序列高度，点击收起'
            }
            onPreviewSize={(size, sizeOptions) =>
              panels.setPanelSize('filmstrip', size, sizeOptions)
            }
            onCommitSize={(size) => panels.setPanelSize('filmstrip', size)}
            onSetCustomSize={(size) =>
              panels.setPanelSize('filmstrip', size, { allowCollapseRange: true })
            }
            onSetCollapsed={(collapsed) => panels.setPanelCollapsed('filmstrip', collapsed)}
          />
          <div
            id={WORKBENCH_IDS.filmstrip}
            className="workbench-pane workbench-pane-filmstrip"
            inert={panels.filmstripCollapsed || undefined}
            aria-hidden={panels.filmstripCollapsed || undefined}
          >
            <Filmstrip
              key={`${state.subject}\u0000${state.series}\u0000${state.activeRepeat ?? ''}`}
              subject={state.subject}
              series={state.series}
              frames={state.frames}
              currentFrame={state.frame}
              context={state.context}
              branches={state.branches}
              activeRepeat={state.activeRepeat}
              collapsed={panels.filmstripCollapsed}
              onSelectFrame={state.selectFrame}
              onManageBranches={requestBranches}
            />
          </div>
        </div>
      ) : null}
    </div>
    {overlays}
    </>
  );
}
