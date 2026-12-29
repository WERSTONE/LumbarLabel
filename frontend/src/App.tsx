import { useCallback, useEffect, useRef, useState } from 'react';
import { getApiBase, getApiConfigError, hasApiToken } from './api/client';
import {
  VERTEBRAE,
  type AgentJobSnapshot,
  type FrameDetail,
  type FrameStatus,
  type ReviewQueueItem,
  type Vertebra,
} from './api/types';
import { clamp, normalizeDeg } from './geometry';
import { AgentPanel } from './components/AgentPanel';
import { BatchDialog } from './components/BatchDialog';
import { BranchesDialog } from './components/BranchesDialog';
import { Canvas, type CanvasHandle } from './components/Canvas';
import { ConfirmDialog } from './components/ConfirmDialog';
import { EmptyCard } from './components/EmptyState';
import { ExportDialog } from './components/ExportDialog';
import { Filmstrip } from './components/Filmstrip';
import { Icon } from './components/Icons';
import { Inspector } from './components/Inspector';
import { MissingDialog } from './components/MissingDialog';
import { QcDialog } from './components/QcDialog';
import {
  RepeatAggregateDialog,
  RepeatCompareDialog,
  RepeatsDialog,
} from './components/RepeatDialogs';
import { ReviewQueueDialog } from './components/ReviewQueueDialog';
import { SettingsDialog } from './components/SettingsDialog';
import { ShortcutsDialog } from './components/ShortcutsDialog';
import { Sidebar, type SidebarHandle } from './components/Sidebar';
import { Titlebar } from './components/Titlebar';
import { Toast } from './components/Toast';
import { Toolbar } from './components/Toolbar';
import { useAgent } from './hooks/useAgent';
import { useAppState } from './hooks/useAppState';

type DialogState =
  | { type: 'missing'; vertebra: Vertebra }
  | { type: 'delete'; vertebra: Vertebra }
  | { type: 'deleteTemplate'; vertebra: Vertebra; sourceImage: string }
  | { type: 'batch'; vertebra: Vertebra }
  | { type: 'carry' }
  | { type: 'confirmFrame' }
  | { type: 'branches' }
  | { type: 'qc' }
  | { type: 'reviewQueue' }
  | { type: 'leaveRepeat'; nextSeries: string }
  | { type: 'leaveRepeatSubject'; nextSubject: string }
  | { type: 'export' }
  | { type: 'repeats' }
  | { type: 'repeatCompare'; repeat: string }
  | { type: 'repeatAggregate' }
  | { type: 'shortcuts' }
  | { type: 'settings' }
  | null;

function frameDraftEntries(
  detail: FrameDetail | undefined,
): Array<{ vertebra: string; ai: boolean }> {
  if (!detail) return [];
  const entries: Array<{ vertebra: string; ai: boolean }> = [];
  const collect = (records: Record<string, { review_state?: string; source?: string }> | undefined) => {
    if (!records) return;
    for (const [vertebra, record] of Object.entries(records)) {
      if (record?.review_state !== 'draft') continue;
      entries.push({
        vertebra,
        ai: Boolean(record.source?.toLowerCase().startsWith('llm')),
      });
    }
  };
  collect(detail.vertebrae);
  collect(detail.missing);
  return entries.sort(
    (a, b) =>
      VERTEBRAE.indexOf(a.vertebra as Vertebra) - VERTEBRAE.indexOf(b.vertebra as Vertebra),
  );
}

function confirmFrameMessage(entries: Array<{ vertebra: string; ai: boolean }>): string {
  const list = entries
    .map((entry) => `${entry.vertebra}${entry.ai ? '（AI）' : ''}`)
    .join('、');
  return `将确认当前帧的 ${entries.length} 条草稿：${list}。未记录椎体保持不变；可用撤销恢复。`;
}

function isTypingTarget(target: EventTarget | null): boolean {
  if (!(target instanceof HTMLElement)) return false;
  const tag = target.tagName;
  return (
    tag === 'INPUT' ||
    tag === 'TEXTAREA' ||
    tag === 'SELECT' ||
    target.isContentEditable ||
    target.closest('[contenteditable="true"]') !== null
  );
}

function isInteractiveTarget(target: EventTarget | null): boolean {
  if (!(target instanceof HTMLElement)) return false;
  return Boolean(target.closest('button, a, input, textarea, select, [role="combobox"], [role="button"]'));
}

export default function App() {
  const state = useAppState();
  const canvasRef = useRef<CanvasHandle>(null);
  const sidebarRef = useRef<SidebarHandle>(null);
  const [zoom, setZoom] = useState(1);
  const [dialog, setDialog] = useState<DialogState>(null);
  const [filmstripCollapsed, setFilmstripCollapsed] = useState(() => {
    try {
      return window.localStorage.getItem('lumbarlabel.filmstripCollapsed') === '1';
    } catch {
      return false;
    }
  });

  useEffect(() => {
    try {
      window.localStorage.setItem(
        'lumbarlabel.filmstripCollapsed',
        filmstripCollapsed ? '1' : '0',
      );
    } catch {
      // Storage can be unavailable in restricted webviews; collapse still works.
    }
  }, [filmstripCollapsed]);

  const stateRef = useRef(state);
  stateRef.current = state;
  const dialogRef = useRef<DialogState>(dialog);
  dialogRef.current = dialog;
  const [inspectorTab, setInspectorTab] = useState<'annotate' | 'agent'>('annotate');

  const handleAgentFinished = useCallback((finished: AgentJobSnapshot) => {
    const current = stateRef.current;
    const total = finished.result.drafts.length + finished.result.missing.length;
    if (finished.status === 'completed') {
      if (finished.result.warnings.length > 0) {
        current.showToast(
          `助手完成：${total} 条草稿，${finished.result.warnings.length} 条提示`,
          total > 0 ? 'success' : 'info',
        );
      } else if (total > 0) {
        current.showToast(`助手已生成 ${total} 条草稿`, 'success');
      } else {
        current.showToast('助手已完成', 'success');
      }
    } else if (finished.status === 'cancelled') {
      current.showToast('助手任务已取消', 'info');
    } else {
      current.showToast(`助手失败：${finished.error ?? '未知错误'}`, 'error');
    }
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
    onJobFinished: handleAgentFinished,
  });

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
    void current.undo();
  }, []);

  const handleReviewJump = useCallback((item: ReviewQueueItem) => {
    const current = stateRef.current;
    setDialog(null);
    setInspectorTab('annotate');
    if (!VERTEBRAE.includes(item.vertebra as Vertebra)) return;
    void current.jumpToAgentResult({
      series: item.series,
      frame: item.frame,
      vertebra: item.vertebra as Vertebra,
      repeat: null,
    });
  }, []);

  const handleReviewChanged = useCallback((_item: ReviewQueueItem) => {
    const current = stateRef.current;
    if (!current.subject) return;
    void current.reloadFrame(true);
  }, []);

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
    if (current.candidate || current.templateDraft) {
      current.showToast('请先完成或取消当前操作，再删除模板', 'error');
      return;
    }
    const template = current.activeTemplate;
    if (!template) {
      current.showToast('当前椎体没有可删除的活动模板', 'info');
      return;
    }
    setDialog({
      type: 'deleteTemplate',
      vertebra: current.vertebra,
      sourceImage: template.source_image,
    });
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

  // Global keyboard shortcuts. Dialogs handle their own Escape/Tab.
  useEffect(() => {
    const handler = (event: KeyboardEvent) => {
      if (event.defaultPrevented) return;
      if (dialogRef.current) return;
      const s = stateRef.current;
      const key = event.key;
      const lower = key.toLowerCase();
      const ctrl = event.ctrlKey || event.metaKey;
      const shift = event.shiftKey;

      if (key === 'F5') {
        event.preventDefault();
        void s.reloadFrame();
        return;
      }
      if (key === 'F1') {
        event.preventDefault();
        setDialog({ type: 'shortcuts' });
        return;
      }
      if (ctrl && !event.altKey) {
        if (lower === 'f') {
          event.preventDefault();
          sidebarRef.current?.focusSearch();
          return;
        }
        if (key === ',') {
          event.preventDefault();
          setDialog({ type: 'settings' });
          return;
        }
        if (lower === 's') {
          event.preventDefault();
          if (!s.busy && s.candidate) void s.saveDraft();
          return;
        }
        if (key === '0') {
          event.preventDefault();
          canvasRef.current?.fit();
          return;
        }
        if (key === '1') {
          event.preventDefault();
          canvasRef.current?.actualSize();
          return;
        }
        if (lower === 'z') {
          if (shift) {
            if (!isTypingTarget(event.target)) {
              event.preventDefault();
              void s.redo();
            }
            return;
          }
          if (s.templateDraft && s.templateDraft.stage === 'contour') {
            event.preventDefault();
            s.popDraftPoint();
            return;
          }
          if (!isTypingTarget(event.target)) {
            event.preventDefault();
            void s.undo();
          }
          return;
        }
        if (lower === 'y') {
          if (!isTypingTarget(event.target)) {
            event.preventDefault();
            void s.redo();
          }
          return;
        }
        return;
      }
      if (event.altKey) return;

      if (isTypingTarget(event.target)) return;
      if (
        (key === 'Enter' || key === ' ') &&
        isInteractiveTarget(event.target) &&
        !(s.candidate && key === 'Enter' && !isInteractiveTarget(event.target))
      ) {
        // Let focused buttons/comboboxes handle Enter/Space themselves.
        return;
      }

      if (key === 'Escape') {
        if (s.templateDraft) {
          event.preventDefault();
          if (s.templateDraft.stage === 'ready') s.rewindDraftToEndplate();
          else s.cancelTemplateDraft(true);
          return;
        }
        if (s.candidate) {
          event.preventDefault();
          s.cancelCandidate(true);
        }
        return;
      }

      if (lower >= '1' && lower <= '6' && lower.length === 1) {
        event.preventDefault();
        s.selectVertebra(VERTEBRAE[Number(lower) - 1]);
        return;
      }
      if (lower === 'h') {
        event.preventDefault();
        s.toggleOverlay();
        return;
      }
      if (lower === 'i') {
        event.preventDefault();
        s.toggleInvert();
        return;
      }
      if (lower === 'g') {
        event.preventDefault();
        s.toggleCrosshair();
        return;
      }
      if (lower === 'o') {
        event.preventDefault();
        s.toggleOnionSkin();
        return;
      }
      if (lower === 'm') {
        event.preventDefault();
        requestMissing();
        return;
      }

      const draft = s.templateDraft;
      if (draft) {
        if (key === 'Enter') {
          event.preventDefault();
          if (draft.stage === 'contour') s.closeDraftContour();
          else if (draft.stage === 'ready') void s.saveTemplateDraft();
          return;
        }
        if (key === 'Backspace') {
          event.preventDefault();
          if (draft.stage === 'contour') s.popDraftPoint();
          return;
        }
        if (lower === 'f') {
          event.preventDefault();
          s.flipAction();
          return;
        }
        if (key === 'Tab' || lower === 'x') {
          event.preventDefault();
          s.toggleDraftArcLong();
          return;
        }
        return;
      }

      const cand = s.candidate;
      if (cand) {
        if (lower === 'a' && s.guidance) {
          event.preventDefault();
          s.applyGuidance();
          return;
        }
        const step = shift ? 10 : 1;
        const t = { ...cand.transform };
        if (key === 'ArrowLeft') {
          event.preventDefault();
          t.cx -= step;
          s.updateCandidateTransform(t);
          return;
        }
        if (key === 'ArrowRight') {
          event.preventDefault();
          t.cx += step;
          s.updateCandidateTransform(t);
          return;
        }
        if (key === 'ArrowUp') {
          event.preventDefault();
          t.cy -= step;
          s.updateCandidateTransform(t);
          return;
        }
        if (key === 'ArrowDown') {
          event.preventDefault();
          t.cy += step;
          s.updateCandidateTransform(t);
          return;
        }
        if (key === 'Enter') {
          event.preventDefault();
          void s.confirmCurrent(shift);
          return;
        }
        if (lower === 'f') {
          event.preventDefault();
          s.flipAction();
          return;
        }
        if (key === '[' || key === '-' || key === '_') {
          event.preventDefault();
          t.lam = clamp(t.lam * 0.99, 0.15, 8);
          s.updateCandidateTransform(t);
          return;
        }
        if (key === ']' || key === '=' || key === '+') {
          event.preventDefault();
          t.lam = clamp(t.lam * 1.01, 0.15, 8);
          s.updateCandidateTransform(t);
          return;
        }
        if (key === ',') {
          event.preventDefault();
          t.phi_deg = normalizeDeg(t.phi_deg - 1);
          s.updateCandidateTransform(t);
          return;
        }
        if (key === '.') {
          event.preventDefault();
          t.phi_deg = normalizeDeg(t.phi_deg + 1);
          s.updateCandidateTransform(t);
          return;
        }
        if (lower === 'r') {
          event.preventDefault();
          t.phi_deg = normalizeDeg(t.phi_deg + (shift ? -1 : 1));
          s.updateCandidateTransform(t);
          return;
        }
        if (lower === 's') {
          event.preventDefault();
          t.lam = clamp(t.lam * (shift ? 0.99 : 1.01), 0.15, 8);
          s.updateCandidateTransform(t);
          return;
        }
        return;
      }

      if (key === 'ArrowLeft') {
        event.preventDefault();
        s.navigateFrame(-1);
        return;
      }
      if (key === 'ArrowRight') {
        event.preventDefault();
        s.navigateFrame(1);
        return;
      }
      if (key === 'Delete' || key === 'Backspace') {
        event.preventDefault();
        requestDelete();
        return;
      }
      if (lower === 'f') {
        event.preventDefault();
        s.flipAction();
        return;
      }
      if (lower === 't') {
        event.preventDefault();
        s.enterPlacement();
        return;
      }
      if (lower === 'e') {
        event.preventDefault();
        s.editSelected();
        return;
      }
    };

    window.addEventListener('keydown', handler);
    return () => window.removeEventListener('keydown', handler);
  }, [requestDelete, requestMissing]);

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

  if (state.phase === 'booting') {
    return (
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
    );
  }

  if (state.phase === 'boot-error') {
    const unauthorized = state.bootErrorStatus === 401;
    const apiBase = getApiBase();
    const tokenLoaded = hasApiToken();
    const configError = getApiConfigError();
    return (
      <div className="app-shell app-shell-message">
        <Titlebar contextText={contextText} />
        <div className="message-area">
          <EmptyCard
            icon={unauthorized ? 'lock' : 'alert'}
            title={unauthorized ? 'API 认证失败' : '无法连接本地服务'}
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
                    本地 API 已启用每此启动的访问 token。请从 LumbarLabel 桌面应用启动；
                    浏览器开发模式请连接未启用 token 的本地 API，或确认 Tauri 配置的端口与 token。
                  </div>
                ) : (
                  <div>
                    请在项目根目录启动 Python API：
                    <code className="code-block">
                      python -m lumbarlabel.api --host 127.0.0.1 --port 8765 --data-root
                      &lt;数据目录&gt;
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
    );
  }

  if (state.phase === 'empty') {
    return (
      <div className="app-shell app-shell-message">
        <Titlebar contextText={contextText} />
        <div className="message-area">
          <EmptyCard
            icon="folder"
            title="还没有可标注的对象"
            message="数据根目录中没有找到包含图像的采集对象。"
            hint={
              <div className="empty-hint-block">
                <div>将对象文件夹放入数据根目录后刷新即可。</div>
                <div>
                  也可以指定目录重新启动 API：
                  <code className="code-block">
                    python -m lumbarlabel.api --host 127.0.0.1 --port 8765 --data-root
                    &lt;数据目录&gt;
                  </code>
                </div>
              </div>
            }
            actions={
              <button
                type="button"
                className="btn btn-primary"
                onClick={() => void state.initialize()}
              >
                <Icon name="refresh" size={15} /> 刷新
              </button>
            }
          />
        </div>
      </div>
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
  const canSaveDraft = Boolean(state.candidate) && !busy;
  const canConfirmAny = !busy && Boolean(state.candidate || selectedDraft);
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
  const agentRunning =
    agent.job?.status === 'queued' || agent.job?.status === 'running';
  const canUndoAgent = Boolean(
    agent.job &&
      agent.job.result.history_recorded &&
      agent.job.result.history_label &&
      state.history.undo_label === agent.job.result.history_label &&
      !workflowLocked,
  );

  const dialogVertebra =
    dialog &&
    (dialog.type === 'missing' ||
      dialog.type === 'delete' ||
      dialog.type === 'deleteTemplate' ||
      dialog.type === 'batch')
      ? dialog.vertebra
      : null;
  const dialogMeasurement =
    dialogVertebra && state.context
      ? state.context.frame_detail?.vertebrae?.[dialogVertebra] ?? null
      : null;
  const dialogMissing =
    dialogVertebra && state.context
      ? state.context.frame_detail?.missing?.[dialogVertebra] ?? null
      : null;
  const confirmFrameDrafts = frameDraftEntries(state.context?.frame_detail);

  return (
    <div className="app-shell">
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
        onOpenReviewQueue={() => {
          if (stateRef.current.subject) setDialog({ type: 'reviewQueue' });
        }}
        onOpenQc={() => setDialog({ type: 'qc' })}
        onOpenExport={() => setDialog({ type: 'export' })}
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
        onFlip={state.flipAction}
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
        onConfirm={() => void state.confirmCurrent()}
        onDelete={requestDelete}
        onMissing={requestMissing}
      />

      <div className="workspace">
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
        </main>

        <div className="inspector-shell">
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
              onClick={() => setInspectorTab('agent')}
            >
              助手
              {agentRunning ? (
                <span className="inspector-tab-dot is-running" aria-hidden="true" />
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
            templateChoice={state.templateChoices[state.vertebra] ?? null}
            frameStats={state.stats}
            canPlaceTemplate={canPlaceTemplate}
            canSaveDraft={canSaveDraft}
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
            onFlip={state.flipAction}
            onSaveDraft={() => void state.saveDraft()}
            onConfirm={() => void state.confirmCurrent()}
            onConfirmFrame={requestConfirmFrame}
            onDelete={requestDelete}
            onMissing={requestMissing}
            templateDraft={templateDraft}
            templateDraftGeometry={state.templateDraftGeometry}
            onNewTemplate={() => state.startNewTemplate()}
            onEditTemplate={() => void state.editActiveTemplate()}
            onDeleteTemplate={requestDeleteTemplate}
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
            <AgentPanel
              subject={state.subject}
              series={state.series}
              frame={state.frame}
              frames={state.frames}
              repeat={state.activeRepeat}
              vertebra={state.vertebra}
              config={agent.config}
              configLoading={agent.configLoading}
              configError={agent.configError}
              job={agent.job}
              starting={agent.starting}
              error={agent.startError}
              onRetryConfig={() => void agent.loadConfig()}
              onOpenSettings={() => setDialog({ type: 'settings' })}
              onStart={agent.startJob}
              onCancel={() => void agent.cancelJob()}
              onJump={handleAgentJump}
              onUndoJob={handleAgentUndo}
              canUndoJob={canUndoAgent}
              recentJobs={agent.recentJobs}
              onSelectJob={agent.selectJob}
            />
          )}
        </div>
      </div>

      {state.subject && state.series && state.frames.length > 0 ? (
        <Filmstrip
          subject={state.subject}
          series={state.series}
          frames={state.frames}
          currentFrame={state.frame}
          context={state.context}
          branches={state.branches}
          activeRepeat={state.activeRepeat}
          collapsed={filmstripCollapsed}
          onToggleCollapsed={() => setFilmstripCollapsed((value) => !value)}
          onSelectFrame={state.selectFrame}
          onManageBranches={requestBranches}
        />
      ) : null}

      <Toast toast={state.toast} onDismiss={state.dismissToast} />

      {dialog?.type === 'missing' && dialogVertebra ? (
        <MissingDialog
          vertebra={dialogVertebra}
          record={dialogMissing}
          measurement={dialogMeasurement}
          onClose={() => setDialog(null)}
          onSubmit={state.submitMissing}
          onClear={() => state.clearMissing(dialogVertebra)}
        />
      ) : null}

      {dialog?.type === 'confirmFrame' ? (
        <ConfirmDialog
          title="确认整帧草稿？"
          message={confirmFrameMessage(confirmFrameDrafts)}
          confirmLabel="确认整帧"
          onCancel={() => setDialog(null)}
          onConfirm={() => {
            const current = stateRef.current;
            const drafts = frameDraftEntries(current.context?.frame_detail);
            setDialog(null);
            if (drafts.length === 0) return;
            void state.confirmFrame();
          }}
        />
      ) : null}

      {dialog?.type === 'delete' && dialogVertebra ? (
        <ConfirmDialog
          title={`删除 ${dialogVertebra} 标注？`}
          message={
            dialogMissing?.review_state === 'confirmed' ||
            dialogMeasurement?.review_state === 'confirmed'
              ? dialogMissing && !dialogMeasurement
                ? `将清除 ${dialogVertebra} 已确认的缺失记录，并立即保存；可用撤销恢复。`
                : `将删除 ${dialogVertebra} 已确认的标注，并立即保存；可用撤销恢复。`
              : dialogMissing && !dialogMeasurement
                ? `将清除 ${dialogVertebra} 在当前帧的缺失记录，并立即保存。`
                : `将删除 ${dialogVertebra} 在当前帧的标注，并立即保存。`
          }
          confirmLabel="删除"
          danger
          onCancel={() => setDialog(null)}
          onConfirm={() => {
            setDialog(null);
            void state.deleteSelected();
          }}
        />
      ) : null}

      {dialog?.type === 'deleteTemplate' ? (
        <ConfirmDialog
          title={`删除 ${dialog.vertebra} 模板变体？`}
          message={`将删除来源为 ${dialog.sourceImage} 的活动模板变体；其他来源的模板会保留，已标注帧不受影响。`}
          confirmLabel="删除模板"
          danger
          onCancel={() => setDialog(null)}
          onConfirm={() => {
            const target = dialog.vertebra;
            const source = dialog.sourceImage;
            setDialog(null);
            void state.deleteTemplateVariant(target, source);
          }}
        />
      ) : null}

      {dialog?.type === 'batch' ? (
        <BatchDialog
          vertebra={dialog.vertebra}
          repeatId={state.activeRepeat}
          onClose={() => setDialog(null)}
          onSubmit={(count, allTemplates) =>
            state.batchApply(dialog.vertebra, count, allTemplates)
          }
        />
      ) : null}

      {dialog?.type === 'carry' ? (
        <ConfirmDialog
          title={
            state.activeRepeat
              ? `沿用上一帧标注（盲标 ${state.activeRepeat}）？`
              : '沿用上一帧标注？'
          }
          message={
            state.activeRepeat
              ? `将在盲标副本 ${state.activeRepeat} 内，把上一帧该副本的全部椎体标注复制到当前帧作为草稿，仅填充当前帧未记录的椎体；不会影响原始标注。`
              : '将上一帧的全部椎体标注复制到当前帧作为草稿，仅填充当前帧未记录的椎体。'
          }
          confirmLabel="沿用"
          onCancel={() => setDialog(null)}
          onConfirm={() => {
            setDialog(null);
            void state.carryPrevious();
          }}
        />
      ) : null}

      {dialog?.type === 'branches' && state.subject && state.series ? (
        <BranchesDialog
          subject={state.subject}
          series={state.series}
          branches={state.branches}
          frames={state.frames}
          currentFrame={state.frame}
          onClose={() => setDialog(null)}
          onRefresh={state.refreshBranches}
          onSave={state.saveBranch}
          onDelete={state.deleteBranch}
          onJump={(frameName) => state.selectFrame(frameName)}
        />
      ) : null}

      {dialog?.type === 'qc' && state.subject ? (
        <QcDialog
          subject={state.subject}
          repeatActive={state.activeRepeat}
          onClose={() => setDialog(null)}
          loadIssues={state.runQc}
          onJump={(issue) => void state.jumpToQcIssue(issue)}
        />
      ) : null}

      {dialog?.type === 'reviewQueue' && state.subject ? (
        <ReviewQueueDialog
          subject={state.subject}
          repeatActive={state.activeRepeat}
          onClose={() => setDialog(null)}
          onJump={handleReviewJump}
          onChanged={handleReviewChanged}
          onNotify={handleReviewNotify}
        />
      ) : null}

      {dialog?.type === 'leaveRepeat' ? (
        <ConfirmDialog
          title="切换序列？"
          message={`将离开盲标副本 ${state.activeRepeat ?? ''} 并切换到 ${dialog.nextSeries}；盲标记录会保留，可稍后重新进入。`}
          confirmLabel="切换序列"
          onCancel={() => setDialog(null)}
          onConfirm={() => {
            const next = dialog.nextSeries;
            setDialog(null);
            stateRef.current.selectSeries(next);
          }}
        />
      ) : null}

      {dialog?.type === 'leaveRepeatSubject' ? (
        <ConfirmDialog
          title="切换对象？"
          message={`将离开盲标副本 ${state.activeRepeat ?? ''} 并切换对象；盲标记录会保留，可稍后重新进入。`}
          confirmLabel="切换对象"
          onCancel={() => setDialog(null)}
          onConfirm={() => {
            const next = dialog.nextSubject;
            setDialog(null);
            stateRef.current.selectSubject(next);
          }}
        />
      ) : null}

      {dialog?.type === 'export' && state.subject ? (
        <ExportDialog
          subject={state.subject}
          repeatActive={state.activeRepeat}
          onClose={() => setDialog(null)}
          onExport={state.exportData}
          onLoadSummary={state.runExportSummary}
        />
      ) : null}

      {dialog?.type === 'repeats' && state.subject ? (
        <RepeatsDialog
          frameLabel={`${state.subject} · ${state.series ?? ''} · ${state.frame ?? ''}`}
          activeRepeat={state.activeRepeat}
          repeatIds={state.repeatIds}
          onClose={() => setDialog(null)}
          onSwitch={state.selectRepeat}
          onStart={state.startRepeat}
          onRefresh={state.refreshRepeatIds}
          onDelete={state.deleteRepeat}
          onOpenCompare={(repeat) => setDialog({ type: 'repeatCompare', repeat })}
          onOpenAggregate={() => setDialog({ type: 'repeatAggregate' })}
        />
      ) : null}

      {dialog?.type === 'repeatCompare' ? (
        <RepeatCompareDialog
          frameLabel={`${state.subject ?? ''} · ${state.series ?? ''} · ${state.frame ?? ''}`}
          repeatIds={state.repeatIds}
          initialRepeat={dialog.repeat}
          onClose={() => setDialog(null)}
          onLoad={state.getRepeatCompare}
        />
      ) : null}

      {dialog?.type === 'repeatAggregate' && state.subject ? (
        <RepeatAggregateDialog
          subject={state.subject}
          onClose={() => setDialog(null)}
          onLoad={state.getRepeatAggregate}
        />
      ) : null}

      {dialog?.type === 'shortcuts' ? (
        <ShortcutsDialog onClose={() => setDialog(null)} />
      ) : null}

      {dialog?.type === 'settings' ? (
        <SettingsDialog
          config={agent.config}
          configLoading={agent.configLoading}
          configError={agent.configError}
          onClose={() => setDialog(null)}
          onRetryConfig={() => void agent.loadConfig()}
          onSave={agent.saveConfig}
          onTest={agent.testConnection}
          onTestCapabilities={agent.testCapabilities}
        />
      ) : null}
    </div>
  );
}
