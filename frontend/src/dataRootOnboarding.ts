import type { DataRootScanResponse } from './api/types';

export const RECENT_DATA_ROOTS_KEY = 'lumbarlabel.recentDataRoots';
export const MAX_RECENT_DATA_ROOTS = 5;

export interface RootScanState {
  status: 'idle' | 'loading' | 'ready' | 'error';
  scan?: DataRootScanResponse;
  error?: string;
}

export interface PendingDataRoot {
  path: string;
  status: 'scanning' | 'ready' | 'invalid';
  scan?: DataRootScanResponse;
  error?: string;
}

export function readRecentDataRoots(): string[] {
  try {
    const raw = window.localStorage.getItem(RECENT_DATA_ROOTS_KEY);
    if (!raw) return [];
    const parsed: unknown = JSON.parse(raw);
    if (!Array.isArray(parsed)) return [];
    const seen = new Set<string>();
    const result: string[] = [];
    for (const item of parsed) {
      if (typeof item !== 'string') continue;
      const trimmed = item.trim();
      if (!trimmed || seen.has(trimmed)) continue;
      seen.add(trimmed);
      result.push(trimmed);
      if (result.length >= MAX_RECENT_DATA_ROOTS) break;
    }
    return result;
  } catch {
    return [];
  }
}

export function storeRecentDataRoots(roots: string[]): void {
  try {
    window.localStorage.setItem(
      RECENT_DATA_ROOTS_KEY,
      JSON.stringify(roots.slice(0, MAX_RECENT_DATA_ROOTS)),
    );
  } catch {
    // Storage can be unavailable in restricted webviews; onboarding still works.
  }
}

export function mergeRecentDataRoot(roots: string[], root: string): string[] {
  const trimmed = root.trim();
  if (!trimmed) return roots;
  const next = [trimmed, ...roots.filter((item) => item !== trimmed)].slice(
    0,
    MAX_RECENT_DATA_ROOTS,
  );
  if (next.length === roots.length && next.every((item, index) => item === roots[index])) {
    return roots;
  }
  return next;
}

/** Validate a read-only scan response; returns a user-facing problem or null. */
export function scanResultIssue(scan: DataRootScanResponse | null | undefined): string | null {
  if (!scan || typeof scan !== 'object') return '扫描结果无效，请重试。';
  if (scan.error) return scan.error;
  if (!scan.exists) return '数据目录不存在，请检查路径或重新选择。';
  if (!scan.is_dir) return '所选路径不是目录，请重新选择。';
  if (!scan.readable) return '数据目录不可读，请检查权限或重新选择。';
  if (
    typeof scan.subject_count !== 'number' ||
    typeof scan.series_count !== 'number' ||
    typeof scan.total_images !== 'number'
  ) {
    return '扫描结果无效，请重试。';
  }
  return null;
}

export function scanSummaryText(scan: DataRootScanResponse): string {
  return `找到 ${scan.subject_count} 个对象 / ${scan.series_count} 个序列 / ${scan.total_images} 张图像`;
}

export function scanStatsText(scan: DataRootScanResponse): string {
  return `${scan.subject_count} 个对象 · ${scan.series_count} 个序列 · ${scan.total_images} 张图像`;
}

export function scanObjectHint(root?: string | null): string {
  const base = root?.trim() || '<数据目录>';
  return `请放入 ${base}/<对象>/<序列>/<图像>，例如 ${base}/0001/高剂量X线/R01.jpg。`;
}
