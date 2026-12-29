import type { MouseEvent } from 'react';
import type { FrameStatus } from '../api/types';
import { isTauriRuntime } from '../env';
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
  onOpenQc?: () => void;
  onOpenExport?: () => void;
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
  onOpenQc,
  onOpenExport,
}: TitlebarProps) {
  const tauri = isTauriRuntime();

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
        <span className="titlebar-app" data-tauri-drag-region>
          LumbarLabel
        </span>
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
                ? `撤销：${undoLabel}（Ctrl+Z）`
                : '撤销（Ctrl+Z）'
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
                ? `重做：${redoLabel}（Ctrl+Shift+Z）`
                : '重做（Ctrl+Shift+Z / Ctrl+Y）'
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
            aria-label={repeatActive ? `盲标 ${repeatActive}` : '盲标重复性'}
            title="盲标 / 重复性管理"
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
            aria-label="导出结果"
            title="导出结果（CSV / LabelMe / 分支 / 全部）"
            onClick={onOpenExport}
          >
            <Icon name="download" size={15} />
          </button>
        ) : null}
        {onOpenReviewQueue ? (
          <button
            type="button"
            className="icon-btn titlebar-help"
            data-no-drag
            aria-label="待复核队列"
            title="待复核队列"
            onClick={onOpenReviewQueue}
          >
            <Icon name="inbox" size={15} />
          </button>
        ) : null}
        {onOpenQc ? (
          <button
            type="button"
            className="icon-btn titlebar-help"
            data-no-drag
            aria-label="可疑帧检查"
            title="可疑帧检查（QC）"
            onClick={onOpenQc}
          >
            <Icon name="qc" size={15} />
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
