import {
  VERTEBRAE,
  type TemplateImportResponse,
  type TemplateVariant,
} from '../api/types';

export function templateBasename(path: string | null | undefined): string {
  if (!path) return '未知来源';
  return path.replace(/\\/g, '/').split('/').pop() || path;
}

export function templateLevels(
  templates: Record<string, TemplateVariant[]> | null | undefined,
): string[] {
  if (!templates) return [];
  const keys = Object.keys(templates).filter(
    (key) => Array.isArray(templates[key]) && templates[key].length > 0,
  );
  const known = VERTEBRAE.filter((level) => keys.includes(level));
  const extra = keys
    .filter((key) => !(VERTEBRAE as readonly string[]).includes(key))
    .sort();
  return [...known, ...extra];
}

export function summarizeTemplateVariants(variants: TemplateVariant[]): string {
  if (!variants || variants.length === 0) return '无模板';
  const items = variants.map((variant) => {
    const active = variant.active ? ' 当前' : '';
    return `v${variant.version}${active} · ${templateBasename(variant.source_image)}`;
  });
  return `${variants.length} 个变体：${items.join(' / ')}`;
}

export function localizeTemplateSkipReason(reason: string | null | undefined): string {
  const raw = (reason ?? '').trim();
  if (!raw) return '未知原因';
  if (raw === 'source_exists' || /already|exist|duplicate|已存在|同名/i.test(raw)) {
    return '来源已存在';
  }
  if (
    raw === 'no_source_template' ||
    /no.*template|missing|not.?found|无模板|没有模板/i.test(raw)
  ) {
    return '来源无模板';
  }
  return raw;
}

export function summarizeTemplateImportResult(response: TemplateImportResponse): {
  message: string;
  tone: 'success' | 'info';
  importedCount: number;
  skippedCount: number;
} {
  const importedCount = Object.values(response.imported ?? {}).reduce(
    (sum, list) => sum + (Array.isArray(list) ? list.length : 0),
    0,
  );
  const skipped = Array.isArray(response.skipped) ? response.skipped : [];
  const skippedCount = skipped.length;
  const reasons = Array.from(
    new Set(skipped.map((entry) => localizeTemplateSkipReason(entry?.reason))),
  );
  let message = `已从 ${response.source_subject ?? '来源对象'} 导入 ${importedCount} 个模板`;
  if (skippedCount > 0) {
    message += `，跳过 ${skippedCount} 条${reasons.length ? `（${reasons.join('、')}）` : ''}`;
  }
  return {
    message,
    tone: skippedCount > 0 ? 'info' : 'success',
    importedCount,
    skippedCount,
  };
}
