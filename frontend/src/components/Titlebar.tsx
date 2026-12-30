import type { MouseEvent } from 'react';
import type { FrameStatus } from '../api/types';
import { isTauriRuntime, modifierLabel } from '../env';
import { FRAME_STATUS_COLORS, FRAME_STATUS_LABELS } from '../state';
import { Icon } from './Icons';

interface TitlebarProps {
  contextText: string;
  status?: FrameStatus | null;
  repeatActive?: string | null;
  canUndo?: boolean;
  canRedo?: boolean;
  undoLabel?: string | null;
  redoLabel?: string | null;
  onUndo?: () => void;
  onRedo?: () => void;
  onOpenShortcuts?: () => void;
  onOpenSettings?: () => void;
  onOpenRepeats?: () => void;
  onOpenReviewQueue?: () => void;
  reviewCount?: number;
  onOpenBackup?: () => void;
  backupIssueCount?: number;
  onOpenQc?: () => void;
  onOpenCurves?: () => void;
  onOpenHistory?: () => void;
  onOpenExport?: () => void;
  exportDisabled?: boolean;
  exportDisabledReason?: string;
}

async function currentWindow() {
  const mod = await import('@tauri-apps/api/window');
  return mod.getCurrentWindow();
}

export function Titlebar({
  contextText,
  status,
  repeatActive,
  canUndo = false,
  canRedo = false,
  undoLabel,
  redoLabel,
  onUndo,
  onRedo,
  onOpenShortcuts,
  onOpenSettings,
  onOpenRepeats,
  onOpenReviewQueue,
  reviewCount = 0,
  onOpenBackup,
  backupIssueCount = 0,
  onOpenQc,
  onOpenCurves,
  onOpenHistory,
  onOpenExport,
  exportDisabled = false,
  exportDisabledReason,
}: TitlebarProps) {
  const tauri = isTauriRuntime();
  const mod = modifierLabel();

  const trafficAction = async (action: 'close' | 'minimize' | 'maximize') => {
    if (!tauri) {
      // Plain browser: decorative controls only; drop focus like a native chrome click.
      const active = document.activeElement;
      if (active instanceof HTMLElement) active.blur();
      return;
    }
    try {
      const win = await currentWindow();
      if (action === 'close') await win.close();
      else if (action === 'minimize') await win.minimize();
      else await win.toggleMaximize();
    } catch {
      // Ignore window-manager failures (e.g. permissions in dev preview).
    }
  };

  const handleMouseDown = (event: MouseEvent<HTMLElement>) => {
    if (event.button !== 0) return;
    const target = event.target as HTMLElement;
    if (target.closest('[data-no-drag]')) return;
    if (!tauri) return;
    if (event.detail > 1) return;
    event.preventDefault();
    currentWindow()
      .then((win) => win.startDragging())
      .catch(() => undefined);
  };

  const handleDoubleClick = (event: MouseEvent<HTMLElement>) => {
    const target = event.target as HTMLElement;
    if (target.closest('[data-no-drag]')) return;
    if (!tauri) return;
    trafficAction('maximize');
  };

  return (
    <header
      className="titlebar"
      data-tauri-drag-region
      onMouseDown={handleMouseDown}
      onDoubleClick={handleDoubleClick}
    >
      <div className="titlebar-left">
        <div className="traffic-lights" data-no-drag aria-label="窗口控制">
          <button
            type="button"
            className="traffic traffic-close"
            aria-label="关闭窗口"
            title={tauri ? '关闭' : '关闭（仅桌面应用可用）'}
            onClick={() => trafficAction('close')}
          >
            <span className="traffic-glyph" aria-hidden="true">
              ×
            </span>
          </button>
          <button
            type="button"
            className="traffic traffic-minimize"
            aria-label="最小化窗口"
            title={tauri ? '最小化' : '最小化（仅桌面应用可用）'}
            onClick={() => trafficAction('minimize')}
          >
            <span className="traffic-glyph" aria-hidden="true">
              −
            </span>
          </button>
          <button
            type="button"
            className="traffic traffic-zoom"
            aria-label="缩放窗口"
            title={tauri ? '最大化/还原' : '缩放（仅桌面应用可用）'}
            onClick={() => trafficAction('maximize')}
          >
            <span className="traffic-glyph" aria-hidden="true">
              +
            </span>
          </button>
        </div>
      </div>

      <div className="titlebar-context" title={contextText} data-tauri-drag-region>
        {contextText}
      </div>

      <div className="titlebar-right">
        {onUndo ? (
          <button
            type="button"
            className="icon-btn titlebar-help"
            data-no-drag
            disabled={!canUndo}
            aria-label="撤销"
            title={
              canUndo && undoLabel
                ? `撤销：${undoLabel}（${mod}+Z）`
                : `撤销（${mod}+Z）`
            }
            onClick={onUndo}
          >
            <Icon name="undo" size={15} />
          </button>
        ) : null}
        {onRedo ? (
          <button
            type="button"
            className="icon-btn titlebar-help"
            data-no-drag
            disabled={!canRedo}
            aria-label="重做"
            title={
              canRedo && redoLabel
                ? `重做：${redoLabel}（${mod}+Shift+Z）`
                : `重做（${mod}+Shift+Z / ${mod}+Y）`
            }
            onClick={onRedo}
          >
            <Icon name="redo" size={15} />
          </button>
        ) : null}
        {onOpenRepeats ? (
          <button
            type="button"
            className={`titlebar-repeat-btn ${repeatActive ? 'is-active' : ''}`}
            data-no-drag
            aria-label={repeatActive ? `盲标 ${repeatActive}` : '盲标与重复性'}
            title="盲标与重复性管理"
            onClick={onOpenRepeats}
          >
            <Icon name="layers" size={14} />
            <span>{repeatActive ? `盲标 ${repeatActive}` : '盲标'}</span>
          </button>
        ) : null}
        {onOpenExport ? (
          <button
            type="button"
            className="icon-btn titlebar-help"
            data-no-drag
            disabled={exportDisabled}
            aria-label={exportDisabled ? exportDisabledReason ?? '导出不可用' : '导出结果'}
            title={
              exportDisabled
                ? exportDisabledReason ?? '盲标模式下不可导出主标注，请先退出盲标'
                : '导出结果（CSV / LabelMe / 分支 / 全部）'
            }
            onClick={onOpenExport}
          >
            <Icon name="download" size={15} />
          </button>
        ) : null}
        {onOpenReviewQueue ? (
          <button
            type="button"
            className="icon-btn titlebar-help titlebar-queue-btn"
            data-no-drag
            aria-label={
              reviewCount > 0 ? `待复核队列（${reviewCount} 条）` : '待复核队列'
            }
            title={
              repeatActive
                ? `盲标 ${repeatActive} 内 ${reviewCount} 条草稿`
                : reviewCount > 0
                  ? `全项目 ${reviewCount} 条草稿`
                  : '待复核队列'
            }
            onClick={onOpenReviewQueue}
          >
            <Icon name="inbox" size={15} />
            {reviewCount > 0 ? (
              <span className="titlebar-badge" aria-hidden="true">
                {reviewCount > 99 ? '99+' : reviewCount}
              </span>
            ) : null}
          </button>
        ) : null}
        {onOpenQc ? (
          <button
            type="button"
            className="icon-btn titlebar-help"
            data-no-drag
            aria-label="可疑帧检查"
            title="可疑帧检查"
            onClick={onOpenQc}
          >
            <Icon name="qc" size={15} />
          </button>
        ) : null}
        {onOpenCurves ? (
          <button
            type="button"
            className="icon-btn titlebar-help"
            data-no-drag
            aria-label="角度曲线仪表盘"
            title="角度曲线仪表盘"
            onClick={onOpenCurves}
          >
            <Icon name="chart" size={15} />
          </button>
        ) : null}
        {onOpenHistory ? (
          <button
            type="button"
            className="icon-btn titlebar-help"
            data-no-drag
            aria-label="操作历史"
            title="操作历史"
            onClick={onOpenHistory}
          >
            <Icon name="history" size={15} />
          </button>
        ) : null}
        {onOpenBackup ? (
          <button
            type="button"
            className="icon-btn titlebar-help titlebar-backup-btn"
            data-no-drag
            aria-label={
              backupIssueCount > 0
                ? `备份与恢复（${backupIssueCount} 条提示）`
                : '备份与恢复'
            }
            title={
              backupIssueCount > 0
                ? `备份与恢复：发现 ${backupIssueCount} 条标注文件提示`
                : '备份与恢复（备份 / 恢复标注）'
            }
            onClick={onOpenBackup}
          >
            <Icon name="archive" size={15} />
            {backupIssueCount > 0 ? (
              <span className="titlebar-badge titlebar-badge-alert" aria-hidden="true">
                {backupIssueCount > 99 ? '99+' : backupIssueCount}
              </span>
            ) : null}
          </button>
        ) : null}
        {onOpenSettings ? (
          <button
            type="button"
            className="icon-btn titlebar-help"
            data-no-drag
            aria-label="设置"
            title="设置"
            onClick={onOpenSettings}
          >
            <Icon name="settings" size={15} />
          </button>
        ) : null}
        {onOpenShortcuts ? (
          <button
            type="button"
            className="icon-btn titlebar-help"
            data-no-drag
            aria-label="快捷键帮助"
            title="快捷键（F1）"
            onClick={onOpenShortcuts}
          >
            <Icon name="help" size={15} />
          </button>
        ) : null}
        {status ? (
          <span className="titlebar-status" title="当前帧状态">
            <span
              className="status-dot"
              style={{ backgroundColor: FRAME_STATUS_COLORS[status] }}
              aria-hidden="true"
            />
            {FRAME_STATUS_LABELS[status]}
          </span>
        ) : null}
      </div>
    </header>
  );
}
