export function parseBatchCount(raw: string): { value?: number; error?: string } {
  const trimmed = raw.trim();
  if (!trimmed) return { error: '后续帧数需在 1–50 之间。' };
  const value = Number(trimmed);
  if (!Number.isFinite(value)) return { error: '后续帧数需在 1–50 之间。' };
  const rounded = Math.trunc(value);
  if (rounded < 1 || rounded > 50) return { error: '后续帧数需在 1–50 之间。' };
  return { value: rounded };
}

export function batchSkipReasonLabel(reason: string | null | undefined): string {
  const raw = (reason ?? '').trim();
  if (!raw) return '跳过';
  if (/exist|recorded|duplicate|已有|已存在/i.test(raw)) return '已有记录';
  if (/confirm|已确认/i.test(raw)) return '已确认';
  if (/missing|缺失/i.test(raw)) return '缺失记录';
  if (/template|模板/i.test(raw)) return '无可用模板';
  if (/anchor|锚点/i.test(raw)) return '锚点';
  return raw;
}

export function batchFrameSkipSummary(
  skipped: Array<{ vertebra: string; reason: string }>,
): string {
  if (!skipped || skipped.length === 0) return '—';
  const reasons = Array.from(
    new Set(skipped.map((entry) => batchSkipReasonLabel(entry.reason))),
  );
  return `跳过 ${skipped.length}（${reasons.join('、')}）`;
}
