import {
  lazy,
  Suspense,
  useEffect,
  useState,
  type Dispatch,
  type ReactNode,
  type SetStateAction,
} from 'react';
import {
  VERTEBRAE,
  type BackupStatusResponse,
  type ReviewQueueItem,
  type Vertebra,
} from '../api/types';
import { confirmFrameMessage, frameDraftEntries, type DialogState } from '../dialogs';
import type { AgentState } from '../hooks/useAgent';
import type { AppState, ToastTone } from '../hooks/useAppState';
import { summarizeTemplateImportResult } from '../lib/templateImport';
import { BatchDialog } from './BatchDialog';
import { CommandPalette, type CommandAction } from './CommandPalette';
import { ConfirmDialog } from './ConfirmDialog';
import { MissingDialog } from './MissingDialog';
import { ShortcutsDialog } from './ShortcutsDialog';

// Heavy dialogs are loaded on demand so the initial workspace stays small.
// Each keeps its own Suspense boundary: nested dialogs (Settings → MCP) must
// stay mounted while the top layer resolves.
const BackupDialog = lazy(() =>
  import('./BackupDialog').then((module) => ({ default: module.BackupDialog })),
);
const BranchesDialog = lazy(() =>
  import('./BranchesDialog').then((module) => ({ default: module.BranchesDialog })),
);
const CurveDashboardDialog = lazy(() =>
  import('./CurveDashboardDialog').then((module) => ({
    default: module.CurveDashboardDialog,
  })),
);
const ExportDialog = lazy(() =>
  import('./ExportDialog').then((module) => ({ default: module.ExportDialog })),
);
const HistoryDialog = lazy(() =>
  import('./HistoryDialog').then((module) => ({ default: module.HistoryDialog })),
);
const McpConfigDialog = lazy(() =>
  import('./McpConfigDialog').then((module) => ({ default: module.McpConfigDialog })),
);
const QcDialog = lazy(() =>
  import('./QcDialog').then((module) => ({ default: module.QcDialog })),
);
const ReviewQueueDialog = lazy(() =>
  import('./ReviewQueueDialog').then((module) => ({
    default: module.ReviewQueueDialog,
  })),
);
const SettingsDialog = lazy(() =>
  import('./SettingsDialog').then((module) => ({ default: module.SettingsDialog })),
);
const TemplateImportDialog = lazy(() =>
  import('./TemplateImportDialog').then((module) => ({
    default: module.TemplateImportDialog,
  })),
);
const loadRepeatDialogs = () => import('./RepeatDialogs');
const RepeatsDialog = lazy(() =>
  loadRepeatDialogs().then((module) => ({ default: module.RepeatsDialog })),
);
const RepeatCompareDialog = lazy(() =>
  loadRepeatDialogs().then((module) => ({ default: module.RepeatCompareDialog })),
);
const RepeatAggregateDialog = lazy(() =>
  loadRepeatDialogs().then((module) => ({ default: module.RepeatAggregateDialog })),
);

function DialogLoadingFallback() {
  const [visible, setVisible] = useState(false);
  useEffect(() => {
    const timer = window.setTimeout(() => setVisible(true), 120);
    return () => window.clearTimeout(timer);
  }, []);
  if (!visible) return null;
  return (
    <div className="modal-backdrop" role="status" aria-label="正在载入">
      <span className="spinner" aria-hidden="true" />
    </div>
  );
}

function lazyDialog(children: ReactNode) {
  return <Suspense fallback={<DialogLoadingFallback />}>{children}</Suspense>;
}

interface AppDialogsProps {
  dialog: DialogState;
  setDialog: Dispatch<SetStateAction<DialogState>>;
  state: AppState;
  stateRef: { current: AppState };
  agent: AgentState;
  onReviewJump: (item: ReviewQueueItem) => void;
  onReviewChanged: (item: ReviewQueueItem) => void;
  onReviewNotify: (message: string, tone: ToastTone) => void;
  onBackupChanged?: () => void;
  onBackupStatus?: (status: BackupStatusResponse) => void;
  buildCommands?: () => CommandAction[];
}

export function AppDialogs({
  dialog,
  setDialog,
  state,
  stateRef,
  agent,
  onReviewJump,
  onReviewChanged,
  onReviewNotify,
  onBackupChanged,
  onBackupStatus,
  buildCommands,
}: AppDialogsProps) {
  const showSettings =
    dialog?.type === 'settings' ||
    (dialog?.type === 'mcpConfig' && dialog.returnTo === 'settings');
  const mcpReturnTo =
    dialog?.type === 'mcpConfig' ? dialog.returnTo : undefined;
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
    <>
    {dialog?.type === 'missing' && dialogVertebra ? (
      <MissingDialog
        vertebra={dialogVertebra}
        record={dialogMissing}
        measurement={dialogMeasurement}
        onClose={() => setDialog(null)}
        onSubmit={state.submitMissing}
        onClear={(overwriteConfirmed) =>
          state.clearMissing(dialogVertebra, { overwriteConfirmed })
        }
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

    {dialog?.type === 'overwriteConfirm' ? (
      <ConfirmDialog
        title={
          dialog.action === 'flip'
            ? `覆盖并翻转 ${dialog.vertebra}？`
            : `覆盖 ${dialog.vertebra} 已确认标注？`
        }
        message={
          dialog.action === 'flip'
            ? `将以翻转方向覆盖 ${dialog.vertebra} 已确认的标注并保持已确认状态；可用撤销恢复。`
            : `将覆盖 ${dialog.vertebra} 已确认的标注并保存为已确认；可用撤销恢复。`
        }
        confirmLabel={dialog.action === 'flip' ? '覆盖并翻转' : '覆盖并确认'}
        danger
        onCancel={() => setDialog(null)}
        onConfirm={() => {
          const target = dialog;
          setDialog(null);
          if (target.action === 'confirmCurrent') {
            void stateRef.current.confirmCurrent(target.advance ?? false, {
              overwriteConfirmed: true,
            });
          } else {
            void stateRef.current.flipAction({ overwriteConfirmed: true });
          }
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
        title={`删除 ${dialog.vertebra} 模板？`}
        message={`将删除来源为 ${dialog.sourceImage} 的模板；其他来源的模板会保留，已标注帧不受影响。`}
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
        onPreview={(count, allTemplates, overwriteDrafts) =>
          state.batchPreview(dialog.vertebra, count, allTemplates, overwriteDrafts)
        }
        onSubmit={(count, allTemplates, overwriteDrafts) =>
          state.batchApply(dialog.vertebra, count, allTemplates, overwriteDrafts)
        }
      />
    ) : null}

    {dialog?.type === 'carry' ? (
      <ConfirmDialog
        title={
          state.activeRepeat
            ? `沿用上一帧测量标注（盲标 ${state.activeRepeat}）？`
            : '沿用上一帧测量标注？'
        }
        message={
          state.activeRepeat
            ? `将在盲标副本 ${state.activeRepeat} 内，把上一帧该副本的全部已测量标注（不含缺失记录）复制到当前帧作为草稿，仅填充当前帧未记录的椎体；不会影响主标注。`
            : '将上一帧的全部已测量标注（不含缺失记录）复制到当前帧作为草稿，仅填充当前帧未记录的椎体。'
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
      lazyDialog(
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
        />,
      )
    ) : null}

    {dialog?.type === 'qc' && state.subject ? (
      lazyDialog(
        <QcDialog
          subject={state.subject}
          series={state.series}
          seriesList={state.seriesList}
          repeatActive={state.activeRepeat}
          onClose={() => setDialog(null)}
          loadIssues={state.runQc}
          onJump={(issue) => void state.jumpToQcIssue(issue)}
          onOpenCurves={
            state.series ? () => setDialog({ type: 'curves' }) : undefined
          }
        />,
      )
    ) : null}

    {dialog?.type === 'curves' && state.subject && state.series ? (
      lazyDialog(
        <CurveDashboardDialog
          subject={state.subject}
          series={state.series}
          seriesList={state.seriesList}
          repeat={state.activeRepeat}
          onClose={() => setDialog(null)}
          onJump={(series, frame, vertebra) => {
            setDialog(null);
            const level = vertebra && VERTEBRAE.includes(vertebra as Vertebra)
              ? (vertebra as Vertebra)
              : undefined;
            void stateRef.current.jumpToAgentResult({
              series,
              frame,
              vertebra: level,
              repeat: stateRef.current.activeRepeat ?? null,
            });
          }}
        />,
      )
    ) : null}

    {dialog?.type === 'history' && state.subject ? (
      lazyDialog(
        <HistoryDialog
          subject={state.subject}
          onClose={() => setDialog(null)}
          onJumped={() => void stateRef.current.reloadFrame(true)}
        />,
      )
    ) : null}

    {showSettings ? (
      lazyDialog(
        <SettingsDialog
          dataRoot={state.dataRoot ?? undefined}
          onChangeDataRoot={async (path) => {
            await stateRef.current.changeDataRoot(path);
            stateRef.current.showToast('已切换数据目录', 'success');
          }}
          config={agent.config}
          configLoading={agent.configLoading}
          configError={agent.configError}
          onClose={() => setDialog(null)}
          onRetryConfig={() => void agent.loadConfig()}
          onSave={agent.saveConfig}
          onTest={agent.testConnection}
          onTestCapabilities={agent.testCapabilities}
          onOpenMcpConfig={() => setDialog({ type: 'mcpConfig', returnTo: 'settings' })}
        />,
      )
    ) : null}

    {dialog?.type === 'mcpConfig' ? (
      lazyDialog(
        <McpConfigDialog
          onClose={() =>
            setDialog(mcpReturnTo === 'settings' ? { type: 'settings' } : null)
          }
        />,
      )
    ) : null}

    {dialog?.type === 'reviewQueue' && state.subject ? (
      lazyDialog(
        <ReviewQueueDialog
          subject={state.subject}
          subjects={state.subjects.map((item) => item.name)}
          seriesList={state.seriesList}
          repeatActive={state.activeRepeat}
          onClose={() => setDialog(null)}
          onJump={onReviewJump}
          onChanged={onReviewChanged}
          onNotify={onReviewNotify}
        />,
      )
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
      lazyDialog(
        <ExportDialog
          subject={state.subject}
          repeatActive={state.activeRepeat}
          onClose={() => setDialog(null)}
          onExport={state.exportData}
          onLoadSummary={state.runExportSummary}
        />,
      )
    ) : null}

    {dialog?.type === 'repeats' && state.subject ? (
      lazyDialog(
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
        />,
      )
    ) : null}

    {dialog?.type === 'repeatCompare' ? (
      lazyDialog(
        <RepeatCompareDialog
          frameLabel={`${state.subject ?? ''} · ${state.series ?? ''} · ${state.frame ?? ''}`}
          repeatIds={state.repeatIds}
          initialRepeat={dialog.repeat}
          onClose={() => setDialog(null)}
          onLoad={state.getRepeatCompare}
        />,
      )
    ) : null}

    {dialog?.type === 'repeatAggregate' && state.subject ? (
      lazyDialog(
        <RepeatAggregateDialog
          subject={state.subject}
          onClose={() => setDialog(null)}
          onLoad={state.getRepeatAggregate}
        />,
      )
    ) : null}

    {dialog?.type === 'templateImport' && state.subject ? (
      lazyDialog(
        <TemplateImportDialog
          subject={state.subject}
          subjects={state.subjects.map((item) => item.name)}
          existingTemplates={state.context?.templates}
          initialMode={dialog.initialMode}
          onClose={() => setDialog(null)}
          onImported={(result) => {
            const summary = summarizeTemplateImportResult(result);
            stateRef.current.showToast(summary.message, summary.tone);
            void stateRef.current.reloadFrame(true);
          }}
        />,
      )
    ) : null}

    {dialog?.type === 'backup' && state.subject ? (
      lazyDialog(
        <BackupDialog
          subject={state.subject}
          onClose={() => setDialog(null)}
          onNotify={(message, tone) => stateRef.current.showToast(message, tone)}
          onStatusChange={onBackupStatus}
          onRestored={() => {
            void stateRef.current.reloadFrame(true);
            onBackupChanged?.();
          }}
        />,
      )
    ) : null}

    {dialog?.type === 'command' ? (
      <CommandPalette
        actions={buildCommands?.() ?? []}
        onClose={() => setDialog(null)}
      />
    ) : null}

    {dialog?.type === 'shortcuts' ? (
      <ShortcutsDialog onClose={() => setDialog(null)} />
    ) : null}

    </>
  );
}
