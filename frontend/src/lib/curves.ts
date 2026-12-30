import {
  VERTEBRAE,
  type CurveFramePoint,
  type CurveMeasurementPoint,
  type FrameStatus,
  type QCIssue,
  type ReviewState,
} from '../api/types';

export type CurveMetric = 'angle' | 'lam';

export const CURVE_METRICS: ReadonlyArray<{
  value: CurveMetric;
  label: string;
  unit: string;
}> = [
  { value: 'angle', label: '角度 θ', unit: '°' },
  { value: 'lam', label: 'λ', unit: '' },
];

export const CURVE_COLORS: Record<string, string> = {
  L1: '#64d2ff',
  L2: '#30d158',
  L3: '#ffd60a',
  L4: '#ff9f0a',
  L5: '#ff453a',
  S1: '#bf5af2',
};

const FALLBACK_COLORS = [
  '#64d2ff',
  '#30d158',
  '#ffd60a',
  '#ff9f0a',
  '#ff453a',
  '#bf5af2',
  '#5e5ce6',
  '#ff375f',
];

export interface CurvePoint {
  vertebra: string;
  color: string;
  frame: string;
  order: number;
  index: number;
  value: number;
  reviewState: ReviewState;
  frameStatus: FrameStatus;
}

export interface CurveSeries {
  vertebra: string;
  color: string;
  points: CurvePoint[];
  segments: CurvePoint[][];
}

export interface CurveDomain {
  min: number;
  max: number;
  ticks: number[];
}

export interface CurveRange {
  vertebra: string;
  color: string;
  min: number;
  max: number;
  count: number;
}

export function curveColor(vertebra: string): string {
  if (CURVE_COLORS[vertebra]) return CURVE_COLORS[vertebra];
  const known = VERTEBRAE.indexOf(vertebra as (typeof VERTEBRAE)[number]);
  if (known >= 0) return FALLBACK_COLORS[known % FALLBACK_COLORS.length];
  const hash = Array.from(vertebra).reduce((total, char) => total + char.charCodeAt(0), 0);
  return FALLBACK_COLORS[hash % FALLBACK_COLORS.length];
}

export function orderedVertebrae(vertebrae?: readonly string[] | null): string[] {
  const requested =
    vertebrae && vertebrae.length > 0 ? vertebrae : VERTEBRAE;
  const known = VERTEBRAE.filter((vertebra) => requested.includes(vertebra));
  const extras: string[] = [];
  for (const vertebra of requested) {
    if (
      vertebra &&
      !VERTEBRAE.includes(vertebra as (typeof VERTEBRAE)[number]) &&
      !extras.includes(vertebra)
    ) {
      extras.push(vertebra);
    }
  }
  return [...known, ...extras];
}

export function metricValue(
  point: Pick<CurveMeasurementPoint, 'angle_deg' | 'lam'> | null | undefined,
  metric: CurveMetric,
): number | null {
  if (!point) return null;
  const raw = metric === 'angle' ? point.angle_deg : point.lam;
  const value = Number(raw);
  return Number.isFinite(value) ? value : null;
}

export function metricLabel(metric: CurveMetric): string {
  return metric === 'angle' ? '角度' : 'λ';
}

export function formatMetricValue(value: number, metric: CurveMetric): string {
  if (!Number.isFinite(value)) return '—';
  if (metric === 'angle') return `${value.toFixed(1)}°`;
  return `λ ${value.toFixed(3)}`;
}

export function reviewStateLabel(state: ReviewState): string {
  return state === 'draft' ? '草稿' : '已确认';
}

export function formatCurvePointAriaLabel(
  point: Pick<CurvePoint, 'frame' | 'vertebra' | 'value' | 'reviewState'>,
  metric: CurveMetric,
  issueLabels: readonly string[] = [],
): string {
  const valueText = `${metricLabel(metric)} ${formatMetricValue(point.value, metric)}`;
  const issueText =
    issueLabels.length > 0 ? issueLabels.join('、') : '无';
  return `${point.frame} · ${point.vertebra} · ${valueText} · ${reviewStateLabel(
    point.reviewState,
  )} · 质控疑点：${issueText}`;
}

export function buildCurveSeries(
  frames: readonly CurveFramePoint[],
  vertebrae: readonly string[] | null | undefined,
  metric: CurveMetric,
): CurveSeries[] {
  return orderedVertebrae(vertebrae).map((vertebra) => {
    const color = curveColor(vertebra);
    const points: CurvePoint[] = [];
    const segments: CurvePoint[][] = [];
    let current: CurvePoint[] = [];

    frames.forEach((frame, order) => {
      const measurement = frame.measurements?.[vertebra];
      const value = metricValue(measurement, metric);
      if (value === null || !measurement) {
        if (current.length > 0) {
          segments.push(current);
          current = [];
        }
        return;
      }
      const point: CurvePoint = {
        vertebra,
        color,
        frame: frame.frame,
        order,
        index: frame.index,
        value,
        reviewState: measurement.review_state === 'draft' ? 'draft' : 'confirmed',
        frameStatus: frame.status,
      };
      current.push(point);
      points.push(point);
    });

    if (current.length > 0) segments.push(current);
    return { vertebra, color, points, segments };
  });
}

function niceStep(rawStep: number): number {
  if (!Number.isFinite(rawStep) || rawStep <= 0) return 1;
  const power = Math.floor(Math.log10(rawStep));
  const base = 10 ** power;
  const fraction = rawStep / base;
  let nice = 10;
  if (fraction <= 1) nice = 1;
  else if (fraction <= 2) nice = 2;
  else if (fraction <= 2.5) nice = 2.5;
  else if (fraction <= 5) nice = 5;
  return nice * base;
}

function buildDomain(min: number, max: number): CurveDomain {
  const safeMin = Number.isFinite(min) ? min : 0;
  const safeMax = Number.isFinite(max) ? max : 1;
  const step = niceStep((safeMax - safeMin) / 4 || 1);
  const niceMin = Math.floor(safeMin / step) * step;
  const niceMax = Math.ceil(safeMax / step) * step;
  const count = Math.max(1, Math.round((niceMax - niceMin) / step));
  const ticks: number[] = [];
  for (let i = 0; i <= count; i += 1) {
    ticks.push(Number((niceMin + i * step).toFixed(6)));
  }
  return {
    min: Number(niceMin.toFixed(6)),
    max: Number(niceMax.toFixed(6)),
    ticks,
  };
}

export function computeYDomain(
  curves: readonly CurveSeries[],
  metric: CurveMetric,
): CurveDomain {
  const values = curves.flatMap((series) => series.points.map((point) => point.value));
  if (values.length === 0) {
    if (metric === 'angle') {
      return {
        min: -20,
        max: 20,
        ticks: [-20, -10, 0, 10, 20],
      };
    }
    return {
      min: 0.5,
      max: 1.5,
      ticks: [0.5, 0.75, 1, 1.25, 1.5],
    };
  }

  let min = Math.min(...values);
  let max = Math.max(...values);
  const dataMin = min;
  if (metric === 'angle') {
    min = Math.min(min, 0);
    max = Math.max(max, 0);
  }
  const span = max - min;
  const pad = span === 0 ? (metric === 'angle' ? 5 : 0.1) : span * 0.12;
  min -= pad;
  max += pad;
  if (metric === 'lam' && dataMin > 0) {
    min = Math.max(0.01, min);
  }
  return buildDomain(min, max);
}

export function formatAxisTick(
  value: number,
  metric: CurveMetric,
  ticks: readonly number[] = [],
): string {
  if (metric === 'angle') {
    const rounded = Math.round(value * 10) / 10;
    return `${Number.isInteger(rounded) ? rounded : rounded.toFixed(1)}°`;
  }
  const step =
    ticks.length > 1 ? Math.abs(ticks[1] - ticks[0]) : 0.1;
  const decimals = step < 0.01 ? 3 : 2;
  return value.toFixed(decimals);
}

export function frameDomain(frames: readonly CurveFramePoint[]): {
  min: number;
  max: number;
} {
  const indices = frames
    .map((frame) => Number(frame.index))
    .filter((index) => Number.isFinite(index));
  if (indices.length === 0) return { min: 0, max: 0 };
  return { min: Math.min(...indices), max: Math.max(...indices) };
}

export function xScale(
  domain: { min: number; max: number },
  left: number,
  width: number,
): (index: number) => number {
  if (!Number.isFinite(domain.min) || !Number.isFinite(domain.max) || domain.max === domain.min) {
    return () => left + width / 2;
  }
  const span = domain.max - domain.min;
  return (index: number) => left + ((index - domain.min) / span) * width;
}

export function yScale(
  domain: { min: number; max: number },
  top: number,
  height: number,
): (value: number) => number {
  if (!Number.isFinite(domain.min) || !Number.isFinite(domain.max) || domain.max === domain.min) {
    return () => top + height / 2;
  }
  const span = domain.max - domain.min;
  return (value: number) => top + ((domain.max - value) / span) * height;
}

export function buildSegmentPath(
  points: ReadonlyArray<Pick<CurvePoint, 'index' | 'value'>>,
  xFor: (index: number) => number,
  yFor: (value: number) => number,
): string {
  if (points.length === 0) return '';
  return points
    .map((point, index) => {
      const command = index === 0 ? 'M' : 'L';
      return `${command} ${xFor(point.index).toFixed(2)} ${yFor(point.value).toFixed(2)}`;
    })
    .join(' ');
}

export function stripFrameExtension(name: string): string {
  return String(name ?? '').replace(/\.[^./\\]+$/, '');
}

export function frameIndexByKey(frames: readonly CurveFramePoint[]): Map<string, number> {
  const result = new Map<string, number>();
  frames.forEach((frame, order) => {
    const keys = new Set([
      frame.frame,
      frame.stem,
      stripFrameExtension(frame.frame),
      stripFrameExtension(frame.stem),
    ]);
    for (const key of keys) {
      if (key && !result.has(key)) result.set(key, order);
    }
  });
  return result;
}

export function pointKey(order: number, vertebra: string): string {
  return `${order}::${vertebra}`;
}

export function mapIssuesByPoint(
  frames: readonly CurveFramePoint[],
  issues: readonly QCIssue[],
): Map<string, QCIssue[]> {
  const lookup = frameIndexByKey(frames);
  const result = new Map<string, QCIssue[]>();
  for (const issue of issues) {
    const order =
      lookup.get(issue.frame) ??
      lookup.get(stripFrameExtension(issue.frame));
    if (order === undefined) continue;
    const key = pointKey(order, issue.vertebra);
    const list = result.get(key);
    if (list) list.push(issue);
    else result.set(key, [issue]);
  }
  return result;
}

export function pickAxisTicks<T>(items: readonly T[], maxTicks = 6): T[] {
  if (items.length <= maxTicks) return [...items];
  if (maxTicks <= 1) return [items[0]];
  const result: T[] = [];
  const step = (items.length - 1) / (maxTicks - 1);
  for (let i = 0; i < maxTicks; i += 1) {
    const item = items[Math.round(i * step)];
    if (!result.includes(item)) result.push(item);
  }
  return result;
}

export function countMeasuredFrames(frames: readonly CurveFramePoint[]): number {
  return frames.filter((frame) => Object.keys(frame.measurements ?? {}).length > 0).length;
}

export function vertebraRanges(curves: readonly CurveSeries[]): CurveRange[] {
  return curves
    .filter((series) => series.points.length > 0)
    .map((series) => {
      const values = series.points.map((point) => point.value);
      return {
        vertebra: series.vertebra,
        color: series.color,
        min: Math.min(...values),
        max: Math.max(...values),
        count: series.points.length,
      };
    });
}
