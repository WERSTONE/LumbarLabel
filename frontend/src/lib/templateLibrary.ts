import type { TemplateLibraryEntry } from '../api/types';
import { templateLevels } from './templateImport';

export function libraryEntryLevels(entry: TemplateLibraryEntry): string[] {
  const fromTemplates = entry.templates ? templateLevels(entry.templates) : [];
  if (fromTemplates.length > 0) return fromTemplates;
  return Array.isArray(entry.vertebrae)
    ? entry.vertebrae.filter((level) => typeof level === 'string' && level)
    : [];
}

export function libraryEntryTemplateCount(entry: TemplateLibraryEntry): number {
  if (!entry.templates) return 0;
  return Object.values(entry.templates).reduce(
    (sum, list) => sum + (Array.isArray(list) ? list.length : 0),
    0,
  );
}

export function formatTemplateLibraryTime(
  value: string | null | undefined,
): string {
  if (!value) return '—';
  const date = new Date(value);
  if (Number.isNaN(date.getTime())) return value;
  try {
    return date.toLocaleString('zh-CN', { hour12: false });
  } catch {
    return value;
  }
}
