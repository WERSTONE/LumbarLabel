import type {
  FrameInfo,
  FrameStatus,
  Measurement,
  MissingRecord,
  SeriesInfo,
  SubjectSummary,
  Vertebra,
} from '../../api/types';
import type { Candidate } from '../../state';

export const LABEL_MODE_VALUES = ['full', 'compact', 'off'] as const;
export const IMAGE_MODE_VALUES = [
  'enhanced',
  'denoised',
  'temporal3',
  'temporal8',
  'plain',
] as const;

export function readStoredChoice<T extends string>(
  key: string,
  allowed: readonly T[],
  fallback: T,
): T {
  try {
    const value = window.localStorage.getItem(key);
    if (value && (allowed as readonly string[]).includes(value)) return value as T;
  } catch {
    // Storage can be unavailable in restricted webviews.
  }
  return fallback;
}

export function readStoredFlag(key: string, fallback: boolean): boolean {
  try {
    const value = window.localStorage.getItem(key);
    if (value === '1') return true;
    if (value === '0') return false;
  } catch {
    // Storage can be unavailable in restricted webviews.
  }
  return fallback;
}
export type AppPhase = 'booting' | 'ready' | 'empty' | 'boot-error';
export type ToastTone = 'info' | 'success' | 'error';

export interface ToastState {
  id: number;
  message: string;
  tone: ToastTone;
}

export function normalizeSubjects(raw: unknown): SubjectSummary[] {
  if (!Array.isArray(raw)) return [];
  const result: SubjectSummary[] = [];
  for (const item of raw) {
    if (!item || typeof item !== 'object') continue;
    const record = item as Record<string, unknown>;
    const name = typeof record.name === 'string' ? record.name : '';
    if (!name) continue;
    const series = normalizeSeriesList(record.series);
    result.push({
      name,
      path: typeof record.path === 'string' ? record.path : '',
      series,
      total_images: Number.isFinite(Number(record.total_images))
        ? Number(record.total_images)
        : series.reduce((sum, entry) => sum + entry.count, 0),
    });
  }
  return result;
}

export function normalizeSeriesList(raw: unknown): SeriesInfo[] {
  if (!Array.isArray(raw)) return [];
  const result: SeriesInfo[] = [];
  for (const item of raw) {
    if (!item || typeof item !== 'object') continue;
    const record = item as Record<string, unknown>;
    const name = typeof record.name === 'string' ? record.name : '';
    if (!name) continue;
    result.push({
      name,
      kind: typeof record.kind === 'string' ? record.kind : undefined,
      count: Number.isFinite(Number(record.count)) ? Number(record.count) : 0,
      first: typeof record.first === 'string' ? record.first : undefined,
      last: typeof record.last === 'string' ? record.last : undefined,
    });
  }
  return result;
}

export function normalizeFrameList(raw: unknown): FrameInfo[] {
  if (!Array.isArray(raw)) return [];
  const statuses: FrameStatus[] = ['none', 'partial', 'draft', 'confirmed'];
  const result: FrameInfo[] = [];
  for (const item of raw) {
    if (!item || typeof item !== 'object') continue;
    const record = item as Record<string, unknown>;
    const name = typeof record.name === 'string' ? record.name : '';
    if (!name) continue;
    const rawStatus = record.status;
    const status = statuses.includes(rawStatus as FrameStatus)
      ? (rawStatus as FrameStatus)
      : 'none';
    result.push({
      name,
      stem:
        typeof record.stem === 'string' && record.stem
          ? record.stem
          : name.replace(/\.[^.]+$/, ''),
      status,
      drafts: Number.isFinite(Number(record.drafts)) ? Math.max(0, Number(record.drafts)) : 0,
      ai_drafts: Number.isFinite(Number(record.ai_drafts))
        ? Math.max(0, Number(record.ai_drafts))
        : 0,
    });
  }
  return result;
}

export function transformKey(
  subject: string | null,
  series: string | null,
  vertebra: Vertebra,
): string {
  return `${subject ?? ''}\u0000${series ?? ''}\u0000${vertebra}`;
}

export function frameSignatureHas(
  detail: { vertebrae?: Record<string, Measurement>; missing?: Record<string, MissingRecord> } | undefined,
  vertebra: Vertebra,
): boolean {
  if (!detail) return false;
  return Boolean(detail.vertebrae?.[vertebra] || detail.missing?.[vertebra]);
}

export function countOf(value: unknown): number | null {
  if (typeof value === 'number' && Number.isFinite(value)) return value;
  if (Array.isArray(value)) return value.length;
  return null;
}

export function candidateGuidanceKey(candidate: Candidate): string {
  const t = candidate.transform;
  return [
    candidate.vertebra,
    candidate.stage,
    candidate.template.version,
    candidate.template.source_image,
    t.cx.toFixed(3),
    t.cy.toFixed(3),
    t.lam.toFixed(4),
    t.phi_deg.toFixed(3),
  ].join('|');
}
