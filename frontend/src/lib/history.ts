import type { HistoryLogEntry, HistoryLogResponse, HistoryState } from '../api/types';

export function formatHistoryTime(value: string | null | undefined): string {
  if (value === null || value === undefined) return '—';
  const raw = String(value).trim();
  if (!raw) return '—';
  const date = new Date(raw);
  if (Number.isNaN(date.getTime())) return raw;
  return date.toLocaleString('zh-CN', {
    year: 'numeric',
    month: '2-digit',
    day: '2-digit',
    hour: '2-digit',
    minute: '2-digit',
    hour12: false,
  });
}

export function historyStateLabel(state: HistoryLogEntry['state']): string {
  return state === 'applied' ? '已应用' : '已撤销';
}

export function historyEntryContext(
  entry: Pick<HistoryLogEntry, 'series' | 'frame'>,
): string | null {
  const series = entry.series?.trim() || null;
  const frame = entry.frame?.trim() || null;
  if (series && frame) return `${series} · ${frame}`;
  return series ?? frame;
}

export function requiresHistoryJumpConfirm(target: number, position: number): boolean {
  return target === 0 || Math.abs(target - position) > 1;
}

export function historyJumpConfirmMessage(
  target: number,
  position: number,
  label: string,
): string {
  const steps = Math.abs(target - position);
  if (target < position) {
    return `将撤回 ${steps} 步，跳到：${label}；之后仍可通过重做恢复，直到产生新操作。`;
  }
  return `将重做 ${steps} 步，跳到：${label}；之后仍可通过撤销恢复，直到产生新操作。`;
}

export function historyTargetPosition(entry: Pick<HistoryLogEntry, 'index'>): number {
  return Number(entry.index) + 1;
}

export function isCurrentHistoryEntry(
  entry: Pick<HistoryLogEntry, 'index'>,
  position: number,
): boolean {
  return historyTargetPosition(entry) === position;
}

export function canResetHistory(position: number): boolean {
  return Number.isFinite(position) && position > 0;
}

export function canJumpToHistoryEntry(
  entry: Pick<HistoryLogEntry, 'index'>,
  position: number,
): boolean {
  return historyTargetPosition(entry) !== position;
}

export function sortedHistoryEntries(
  entries: readonly HistoryLogEntry[] | null | undefined,
): HistoryLogEntry[] {
  return [...(entries ?? [])].sort((left, right) => left.index - right.index);
}

export function historyPositionLabel(
  position: number,
  entries: readonly HistoryLogEntry[],
): string {
  if (!Number.isFinite(position) || position <= 0) return '初始状态';
  const matched = entries.find(
    (entry) => historyTargetPosition(entry) === position,
  );
  return matched ? `第 ${position} 步 · ${matched.label}` : `第 ${position} 步`;
}

export function historySummaryText(
  log: Pick<HistoryLogResponse, 'position' | 'entries'> & HistoryState,
): string {
  const entries = log.entries ?? [];
  const total = entries.length;
  const position = Number.isFinite(log.position) ? log.position : 0;
  const undo = log.undo_count ?? Math.max(0, position);
  const redo = log.redo_count ?? Math.max(0, total - position);
  return `当前第 ${position} 步 / 共 ${total} 步 · 可撤销 ${undo} · 可重做 ${redo}`;
}
