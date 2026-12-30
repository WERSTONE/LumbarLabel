import type { ExportFormat, ExportHistoryEntry, ExportScope } from '../api/types';
import { fallbackExportFilename } from '../api/client';

export type ExportScopeMode = 'all' | 'series' | 'range';

export interface ExportPreset {
  confirmedOnly: boolean;
  scopeMode: ExportScopeMode;
  series: string;
  frameStart: string;
  frameEnd: string;
}

export const EXPORT_PRESET_PREFIX = 'lumbarlabel.exportPreset:';

export const EXPORT_SCOPE_MODE_OPTIONS: Array<{
  value: ExportScopeMode;
  label: string;
}> = [
  { value: 'all', label: '全部序列' },
  { value: 'series', label: '指定序列' },
  { value: 'range', label: '指定序列帧区间' },
];

export const EXPORT_FORMAT_LABELS: Record<ExportFormat, string> = {
  csv: '测量表',
  labelme: 'LabelMe',
  branches: '分支',
  all: '全部结果',
  qc_report: '质控报告',
};

export function exportPresetKey(subject: string): string {
  return `${EXPORT_PRESET_PREFIX}${subject}`;
}

export function readExportPreset(subject: string): ExportPreset | null {
  try {
    if (typeof localStorage === 'undefined') return null;
    const raw = localStorage.getItem(exportPresetKey(subject));
    if (!raw) return null;
    const parsed = JSON.parse(raw) as Partial<ExportPreset> | null;
    if (!parsed || typeof parsed !== 'object') return null;
    const scopeMode: ExportScopeMode =
      parsed.scopeMode === 'series' || parsed.scopeMode === 'range'
        ? parsed.scopeMode
        : 'all';
    return {
      confirmedOnly: parsed.confirmedOnly === true,
      scopeMode,
      series: typeof parsed.series === 'string' ? parsed.series : '',
      frameStart: typeof parsed.frameStart === 'string' ? parsed.frameStart : '',
      frameEnd: typeof parsed.frameEnd === 'string' ? parsed.frameEnd : '',
    };
  } catch {
    return null;
  }
}

export function writeExportPreset(subject: string, preset: ExportPreset): void {
  try {
    if (typeof localStorage === 'undefined') return;
    localStorage.setItem(exportPresetKey(subject), JSON.stringify(preset));
  } catch {
    // Preset persistence is best-effort; storage may be unavailable in some shells.
  }
}

export function formatExportTime(value: string | null | undefined): string {
  if (!value) return '—';
  const date = new Date(value);
  if (Number.isNaN(date.getTime())) return value;
  try {
    return date.toLocaleString('zh-CN', { hour12: false });
  } catch {
    return value;
  }
}

export function describeExportHistoryScope(
  entry: Pick<ExportHistoryEntry, 'series' | 'frame_start' | 'frame_end'>,
): string {
  if (!entry.series) return '全部';
  const hasRange = Boolean(entry.frame_start || entry.frame_end);
  if (!hasRange) return `序列 ${entry.series}`;
  const start = entry.frame_start || '起始';
  const end = entry.frame_end || '结束';
  return `序列 ${entry.series} · 帧 ${start}–${end}`;
}

export function describeExportScope(scope: ExportScope | undefined): string {
  if (!scope?.series) return '全部序列';
  const hasRange = Boolean(scope.frame_start || scope.frame_end);
  if (!hasRange) return `序列 ${scope.series}`;
  const start = scope.frame_start || '起始';
  const end = scope.frame_end || '结束';
  return `序列 ${scope.series} · 帧 ${start}–${end}`;
}

/** Backend records the generic zip name while the browser saves a
 * format-specific fallback name; show the filename the user actually got. */
export function displayHistoryFilename(entry: ExportHistoryEntry): string {
  if (
    entry.format !== 'qc_report' &&
    entry.filename === `${entry.subject}_export.zip`
  ) {
    return fallbackExportFilename(
      entry.subject,
      entry.format,
      entry.confirmed_only,
    );
  }
  return entry.filename;
}
