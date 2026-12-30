import { useCallback, useEffect, useRef, useState } from 'react';
import type { HistoryLogResponse } from '../api/types';
import { fetchHistoryLog, jumpHistory, safeErrorMessage } from '../api/client';
import {
  canResetHistory,
  formatHistoryTime,
  historyEntryContext,
  historyJumpConfirmMessage,
  historyStateLabel,
  historySummaryText,
  historyTargetPosition,
  isCurrentHistoryEntry,
  requiresHistoryJumpConfirm,
  sortedHistoryEntries,
} from '../lib/history';
import { ConfirmDialog } from './ConfirmDialog';
import { Icon } from './Icons';
import { Modal } from './Modal';

export interface HistoryDialogProps {
  subject: string;
  onClose: () => void;
  onJumped?: () => void;
}

export function HistoryDialog({ subject, onClose, onJumped }: HistoryDialogProps) {
  const [log, setLog] = useState<HistoryLogResponse | null>(null);
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState<string | null>(null);
  const [actionError, setActionError] = useState<string | null>(null);
  const [notice, setNotice] = useState<string | null>(null);
  const [busy, setBusy] = useState<number | null>(null);
  const [failedTarget, setFailedTarget] = useState<number | null>(null);
  const [pendingTarget, setPendingTarget] = useState<number | null>(null);
  const requestRef = useRef(0);

  const load = useCallback(async () => {
    const token = requestRef.current + 1;
    requestRef.current = token;
    setLoading(true);
    setError(null);
    try {
      const result = await fetchHistoryLog(subject);
      if (token !== requestRef.current) return;
      setLog(result);
    } catch (err) {
      if (token !== requestRef.current) return;
      setError(safeErrorMessage(err));
    } finally {
      if (token === requestRef.current) setLoading(false);
    }
  }, [subject]);

  useEffect(() => {
    void load();
    return () => {
      requestRef.current += 1;
    };
  }, [load]);

  const entries = sortedHistoryEntries(log?.entries);
  const position = log?.position ?? 0;

  const labelForTarget = (target: number) => {
    if (target === 0) return '初始状态';
    const matched = entries.find(
      (entry) => historyTargetPosition(entry) === target,
    );
    return matched?.label ?? `第 ${target} 步`;
  };

  const jumpTo = async (target: number) => {
    if (busy !== null) return;
    const label = labelForTarget(target);
    setBusy(target);
    setActionError(null);
    setFailedTarget(null);
    setNotice(null);
    try {
      await jumpHistory(subject, target);
      onJumped?.();
      setNotice(`已恢复到：${label}`);
      const token = requestRef.current + 1;
      requestRef.current = token;
      setLoading(true);
      try {
        const next = await fetchHistoryLog(subject);
        if (token === requestRef.current) setLog(next);
      } catch (refreshError) {
        if (token === requestRef.current) setActionError(safeErrorMessage(refreshError));
      } finally {
        if (token === requestRef.current) setLoading(false);
      }
    } catch (err) {
      setActionError(safeErrorMessage(err));
      setFailedTarget(target);
    } finally {
      setBusy(null);
    }
  };

  const requestJump = (target: number) => {
    if (busy !== null || loading) return;
    if (requiresHistoryJumpConfirm(target, position)) {
      setPendingTarget(target);
      return;
    }
    void jumpTo(target);
  };

  const handleRetry = () => {
    if (busy !== null) return;
    if (failedTarget !== null) void jumpTo(failedTarget);
    else void load();
  };

  return (
    <Modal
      title={`操作历史 · ${subject}`}
      onClose={onClose}
      width={560}
      className="history-modal"
    >
      <div className="history-summary">
        <div className="history-summary-main">
          <div className="history-summary-title">
            {log ? historySummaryText(log) : '正在读取操作历史…'}
          </div>
          {log ? (
            <div className="history-summary-hint">跳转后重新载入当前帧</div>
          ) : null}
        </div>
        {log && canResetHistory(position) ? (
          <button
            type="button"
            className="btn btn-sm"
            disabled={busy !== null || loading}
            onClick={() => requestJump(0)}
          >
            <Icon name="history" size={13} /> 回到初始状态
          </button>
        ) : null}
      </div>

      {error ? (
        <div className="dialog-error history-error" role="alert">
          <span>{error}</span>
          <button
            type="button"
            className="btn btn-xs"
            disabled={loading}
            onClick={() => void load()}
          >
            重试
          </button>
        </div>
      ) : null}
      {actionError ? (
        <div className="dialog-error history-error" role="alert">
          <span>{actionError}</span>
          <button
            type="button"
            className="btn btn-xs"
            disabled={busy !== null || loading}
            onClick={handleRetry}
          >
            重试
          </button>
        </div>
      ) : null}
      {notice ? (
        <div className="history-notice" role="status">
          <Icon name="check" size={13} /> {notice}
        </div>
      ) : null}

      {loading && !log ? (
        <div className="dialog-loading">
          <span className="spinner spinner-sm" /> 正在读取操作历史…
        </div>
      ) : !log ? (
        error ? null : (
          <div className="dialog-empty">
            <Icon name="history" size={22} />
            <span>还没有可撤销的操作记录</span>
          </div>
        )
      ) : entries.length === 0 ? (
        <div className="dialog-empty">
          <Icon name="history" size={22} />
          <span>还没有可撤销的操作记录</span>
        </div>
      ) : (
        <ol className="history-timeline" aria-label="历史步骤">
          {position === 0 ? (
            <li className="history-origin is-current">
              <span className="history-origin-dot" aria-hidden="true" />
              <span className="history-origin-label">初始状态</span>
              <span className="history-current-badge">当前位置</span>
            </li>
          ) : null}
          {entries.map((entry) => {
            const target = historyTargetPosition(entry);
            const current = isCurrentHistoryEntry(entry, position);
            const undone = entry.state === 'undone';
            return (
              <li
                key={`${entry.index}-${entry.label}-${entry.created_at}`}
                className={`history-entry ${current ? 'is-current' : ''} ${
                  undone ? 'is-undone' : ''
                }`}
              >
                <span className="history-entry-index" aria-hidden="true">
                  {entry.index + 1}
                </span>
                <div className="history-entry-main">
                  <div className="history-entry-label" title={entry.label || undefined}>
                    {entry.label || '未命名操作'}
                  </div>
                  {historyEntryContext(entry) ? (
                    <div className="history-entry-context">
                      {historyEntryContext(entry)}
                    </div>
                  ) : null}
                  <div className="history-entry-meta">
                    <span className="history-entry-time">
                      {formatHistoryTime(entry.created_at)}
                    </span>
                    <span className={`history-state history-state-${entry.state}`}>
                      {historyStateLabel(entry.state)}
                    </span>
                    {current ? <span className="history-current-badge">当前</span> : null}
                  </div>
                </div>
                <button
                  type="button"
                  className={`btn btn-xs history-restore-btn ${
                    undone ? 'is-restorable' : ''
                  }`}
                  disabled={busy !== null || loading || current}
                  aria-label={
                    current
                      ? `当前位置：${entry.label}`
                      : `恢复到此状态：${entry.label}`
                  }
                  title={current ? '当前位置' : '恢复到此状态'}
                  onClick={() => requestJump(target)}
                >
                  {busy === target ? '恢复中…' : current ? '已在此步' : '恢复'}
                </button>
              </li>
            );
          })}
        </ol>
      )}

      {pendingTarget !== null ? (
        <ConfirmDialog
          title={
            pendingTarget === 0
              ? '回到初始状态？'
              : pendingTarget < position
                ? '撤回多个历史步骤？'
                : '重做多个历史步骤？'
          }
          message={historyJumpConfirmMessage(
            pendingTarget,
            position,
            labelForTarget(pendingTarget),
          )}
          confirmLabel={pendingTarget < position ? '确认撤回' : '确认重做'}
          danger={pendingTarget < position}
          onCancel={() => setPendingTarget(null)}
          onConfirm={() => {
            const target = pendingTarget;
            setPendingTarget(null);
            void jumpTo(target);
          }}
        />
      ) : null}
    </Modal>
  );
}
