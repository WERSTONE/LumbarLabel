import { useCallback, useEffect, useRef, useState } from 'react';
import { API_BASE } from './api/client';
import { VERTEBRAE, type FrameStatus, type Vertebra } from './api/types';
import { clamp, normalizeDeg } from './geometry';
import { Canvas, type CanvasHandle } from './components/Canvas';
import { ConfirmDialog } from './components/ConfirmDialog';
import { EmptyCard } from './components/EmptyState';
import { Filmstrip } from './components/Filmstrip';
import { Icon } from './components/Icons';
import { Inspector } from './components/Inspector';
import { MissingDialog } from './components/MissingDialog';
import { ShortcutsDialog } from './components/ShortcutsDialog';
import { Sidebar, type SidebarHandle } from './components/Sidebar';
import { Titlebar } from './components/Titlebar';
import { Toast } from './components/Toast';
import { Toolbar } from './components/Toolbar';
import { useAppState } from './hooks/useAppState';

type DialogState =
  | { type: 'missing'; vertebra: Vertebra }
  | { type: 'delete'; vertebra: Vertebra }
  | { type: 'shortcuts' }
  | null;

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

  const stateRef = useRef(state);
  stateRef.current = state;
  const dialogRef = useRef<DialogState>(dialog);
  dialogRef.current = dialog;

  const requestMissing = useCallback(() => {
    const current = stateRef.current;
    if (current.candidate) {
      current.showToast('请先确认或按 Esc 取消当前操作，再标记缺失', 'error');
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
    if (!current.selected) return;
    if (!current.selectedMeasurement && !current.selectedMissing) return;
    setDialog({ type: 'delete', vertebra: current.selected });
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
      if (lower === 'm') {
        event.preventDefault();
        requestMissing();
        return;
      }

      const cand = s.candidate;
      if (cand) {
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
            message="正在连接本地 API 并扫描对象目录。"
            loading
          />
        </div>
      </div>
    );
  }

  if (state.phase === 'boot-error') {
    return (
      <div className="app-shell app-shell-message">
        <Titlebar contextText={contextText} />
        <div className="message-area">
          <EmptyCard
            icon="alert"
            title="无法连接本地服务"
            message={state.bootError ?? '请求 /api/subjects 失败。'}
            hint={
              <div className="empty-hint-block">
                <div>
                  接口地址：<code>{API_BASE}</code>
                </div>
                <div>
                  请在项目根目录启动 Python API：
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
  const selectedDraft = Boolean(
    state.selectedMeasurement?.review_state === 'draft' ||
      state.selectedMissing?.review_state === 'draft',
  );
  const busy = Boolean(state.busy);
  const canPlaceTemplate = Boolean(
    hasFrame && state.activeTemplate && !candidateActive && !busy,
  );
  const canSaveDraft = Boolean(state.candidate) && !busy;
  const canConfirmAny = !busy && Boolean(state.candidate || selectedDraft);
  const canConfirmFrame =
    !busy && !candidateActive && state.stats.drafts > 0;
  const canDelete =
    !busy &&
    !candidateActive &&
    Boolean(state.selectedMeasurement || state.selectedMissing);
  const canMissing = !busy && !candidateActive && Boolean(state.context);
  const canEdit =
    !busy && !candidateActive && Boolean(state.selectedMeasurement);
  const canFlip =
    !busy &&
    Boolean(
      state.candidate ||
        (state.selectedMeasurement &&
          (state.selectedMeasurement.direction_status == null ||
            state.selectedMeasurement.direction_status === 'measured')),
    );

  const dialogVertebra = dialog && dialog.type !== 'shortcuts' ? dialog.vertebra : null;
  const dialogMeasurement =
    dialogVertebra && state.context
      ? state.context.frame_detail?.vertebrae?.[dialogVertebra] ?? null
      : null;
  const dialogMissing =
    dialogVertebra && state.context
      ? state.context.frame_detail?.missing?.[dialogVertebra] ?? null
      : null;

  return (
    <div className="app-shell">
      <Titlebar
        contextText={contextText}
        status={frameStatus}
        onOpenShortcuts={() => setDialog({ type: 'shortcuts' })}
      />
      <Toolbar
        hasFrame={hasFrame}
        vertebra={state.vertebra}
        onSelectVertebra={state.selectVertebra}
        templateSet={state.templateSet}
        recordedSet={state.recordedSet}
        candidateActive={candidateActive}
        candidateVertebra={state.candidate?.vertebra ?? null}
        hasTemplate={Boolean(state.activeTemplate)}
        canSaveDraft={canSaveDraft}
        canConfirm={canConfirmAny}
        canDelete={canDelete}
        canMissing={canMissing}
        canFlip={canFlip}
        busy={state.busy}
        onPlaceTemplate={state.enterPlacement}
        onCancelCandidate={() => state.cancelCandidate(true)}
        onFlip={state.flipAction}
        invert={state.invert}
        overlay={state.overlay}
        crosshair={state.crosshair}
        labelMode={state.labelMode}
        onToggleInvert={state.toggleInvert}
        onToggleOverlay={state.toggleOverlay}
        onToggleCrosshair={state.toggleCrosshair}
        onLabelModeChange={state.setLabelMode}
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
          onSelectSubject={state.selectSubject}
          seriesList={state.seriesList}
          series={state.series}
          onSelectSeries={state.selectSeries}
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
            labelMode={state.labelMode}
            candidate={state.candidate}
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
          />
        </main>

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
          onSelectMeasurement={state.selectMeasurement}
          onSelectVariant={state.selectTemplateVariant}
          onPlaceTemplate={state.enterPlacement}
          onEditSelected={() => state.editSelected()}
          onFlip={state.flipAction}
          onSaveDraft={() => void state.saveDraft()}
          onConfirm={() => void state.confirmCurrent()}
          onConfirmFrame={() => void state.confirmFrame()}
          onDelete={requestDelete}
          onMissing={requestMissing}
        />
      </div>

      {state.subject && state.series && state.frames.length > 0 ? (
        <Filmstrip
          subject={state.subject}
          series={state.series}
          frames={state.frames}
          currentFrame={state.frame}
          context={state.context}
          onSelectFrame={state.selectFrame}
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

      {dialog?.type === 'delete' && dialogVertebra ? (
        <ConfirmDialog
          title={`删除 ${dialogVertebra} 标注？`}
          message={
            dialogMissing && !dialogMeasurement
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

      {dialog?.type === 'shortcuts' ? (
        <ShortcutsDialog onClose={() => setDialog(null)} />
      ) : null}
    </div>
  );
}
