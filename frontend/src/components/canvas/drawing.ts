import type { Measurement, Point, TemplateVariant } from '../../api/types';
import { conciseGhostReason, type AgentGhost } from '../../lib/agentProcess';
import type { AdjustTransform } from '../../lib/agentAdjust';
import {
  boundingBox,
  buildTemplateDraftGeometry,
  directedAngleDeg,
  fmtSigned,
  handlePositions,
  nearestVertexIndex,
  transformTemplateGeometry,
  wrapDeg,
} from '../../geometry';
import type { Candidate, LabelMode, TemplateDraft } from '../../state';

export interface Viewport {
  scale: number;
  tx: number;
  ty: number;
}

export const RAD = 180 / Math.PI;

const FONT_STACK =
  '-apple-system, BlinkMacSystemFont, "SF Pro Text", "Segoe UI", "Microsoft YaHei UI", sans-serif';

const C_CONFIRMED = '#30d158';
const C_DRAFT = '#64d2ff';
const C_SELECTED = '#ffd60a';
const C_ACCENT = '#0a84ff';
const C_ORANGE = '#ff9f0a';
const C_ROTATE = '#ff375f';
const C_SCALE = '#bf5af2';

const STROKE_CASING = 'rgba(4, 6, 8, 0.55)';
const STROKE_NORMAL = 1.75;
const STROKE_ACTIVE = 2.5;
const ENDPLATE_WIDTH = 3.6;
const HANDLE_RADIUS = 8;
const LABEL_BG = 'rgba(8, 10, 14, 0.88)';
const LABEL_BG_EMPHASIS = 'rgba(6, 8, 12, 0.94)';

function withAlpha(hex: string, alpha: number): string {
  const clean = hex.replace('#', '');
  if (clean.length !== 6) return hex;
  const r = parseInt(clean.slice(0, 2), 16);
  const g = parseInt(clean.slice(2, 4), 16);
  const b = parseInt(clean.slice(4, 6), 16);
  return `rgba(${r}, ${g}, ${b}, ${alpha})`;
}

function roundRectPath(
  ctx: CanvasRenderingContext2D,
  x: number,
  y: number,
  width: number,
  height: number,
  radius: number,
): void {
  const r = Math.min(radius, width / 2, height / 2);
  ctx.beginPath();
  ctx.moveTo(x + r, y);
  ctx.lineTo(x + width - r, y);
  ctx.quadraticCurveTo(x + width, y, x + width, y + r);
  ctx.lineTo(x + width, y + height - r);
  ctx.quadraticCurveTo(x + width, y + height, x + width - r, y + height);
  ctx.lineTo(x + r, y + height);
  ctx.quadraticCurveTo(x, y + height, x, y + height - r);
  ctx.lineTo(x, y + r);
  ctx.quadraticCurveTo(x, y, x + r, y);
  ctx.closePath();
}

export interface LabelRect {
  x: number;
  y: number;
  width: number;
  height: number;
}

export interface LabelBounds {
  width: number;
  height: number;
}

interface ChipLayout {
  text: string;
  width: number;
  height: number;
  padX: number;
}

function measureTextWidth(
  ctx: CanvasRenderingContext2D,
  text: string,
  fontSize: number,
): number {
  try {
    if (typeof ctx.measureText === 'function') {
      const measured = ctx.measureText(text);
      if (measured && Number.isFinite(measured.width)) return measured.width;
    }
  } catch {
    // jsdom test doubles may not implement measureText.
  }
  return Array.from(text).length * fontSize * 0.62;
}

function truncateToWidth(
  ctx: CanvasRenderingContext2D,
  text: string,
  maxWidth: number,
  fontSize: number,
): string {
  if (maxWidth <= 0) return '';
  if (measureTextWidth(ctx, text, fontSize) <= maxWidth) return text;
  const chars = Array.from(text);
  let low = 0;
  let high = chars.length;
  while (low < high) {
    const mid = Math.ceil((low + high) / 2);
    const candidate = `${chars.slice(0, mid).join('')}…`;
    if (measureTextWidth(ctx, candidate, fontSize) <= maxWidth) low = mid;
    else high = mid - 1;
  }
  if (low <= 0) return '…';
  return `${chars.slice(0, low).join('')}…`;
}

function layoutChip(
  ctx: CanvasRenderingContext2D,
  text: string,
  fontSize: number,
  chip: boolean,
  bounds?: LabelBounds | null,
  maxWidth?: number,
): ChipLayout {
  ctx.save();
  ctx.font = `600 ${fontSize}px ${FONT_STACK}`;
  const padX = chip ? 5 : 4;
  const height = fontSize + (chip ? 8 : 7);
  let allowed = Number.POSITIVE_INFINITY;
  if (bounds && bounds.width > 0) allowed = Math.max(16, bounds.width - 6);
  if (typeof maxWidth === 'number' && maxWidth > 0) {
    allowed = Math.min(allowed, maxWidth);
  }
  const innerMax = Number.isFinite(allowed)
    ? Math.max(4, allowed - padX * 2)
    : Number.POSITIVE_INFINITY;
  const fitted = Number.isFinite(innerMax)
    ? truncateToWidth(ctx, text, innerMax, fontSize)
    : text;
  const width = measureTextWidth(ctx, fitted, fontSize) + padX * 2;
  ctx.restore();
  return { text: fitted, width, height, padX };
}

function clampChipPosition(
  x: number,
  yTop: number,
  width: number,
  height: number,
  bounds?: LabelBounds | null,
): { x: number; y: number } {
  if (!bounds || bounds.width <= 0 || bounds.height <= 0) {
    return { x, y: yTop };
  }
  const margin = 3;
  const maxX = Math.max(margin, bounds.width - width - margin);
  const maxY = Math.max(margin, bounds.height - height - margin);
  return {
    x: Math.min(Math.max(margin, x), maxX),
    y: Math.min(Math.max(margin, yTop), maxY),
  };
}

function renderChipLayout(
  ctx: CanvasRenderingContext2D,
  layout: ChipLayout,
  x: number,
  yTop: number,
  color: string,
  fontSize: number,
  chip: boolean,
  emphasis: boolean,
): void {
  ctx.save();
  ctx.font = `600 ${fontSize}px ${FONT_STACK}`;
  ctx.textBaseline = 'middle';
  if (chip) {
    roundRectPath(ctx, x, yTop, layout.width, layout.height, 4);
    ctx.fillStyle = emphasis ? LABEL_BG_EMPHASIS : LABEL_BG;
    ctx.fill();
    ctx.strokeStyle = withAlpha(color, emphasis ? 0.72 : 0.46);
    ctx.lineWidth = 1;
    ctx.stroke();
  } else {
    ctx.fillStyle = 'rgba(0, 0, 0, 0.78)';
    ctx.fillText(layout.text, x + layout.padX + 1, yTop + layout.height / 2 + 1.5);
  }
  ctx.fillStyle = color;
  ctx.fillText(layout.text, x + layout.padX, yTop + layout.height / 2 + 0.5);
  ctx.restore();
}

function drawChip(
  ctx: CanvasRenderingContext2D,
  x: number,
  yTop: number,
  text: string,
  color: string,
  fontSize: number,
  chip = true,
  emphasis = false,
  bounds?: LabelBounds | null,
  maxWidth?: number,
): LabelRect {
  const layout = layoutChip(ctx, text, fontSize, chip, bounds, maxWidth);
  const pos = clampChipPosition(x, yTop, layout.width, layout.height, bounds);
  renderChipLayout(ctx, layout, pos.x, pos.y, color, fontSize, chip, emphasis);
  return { x: pos.x, y: pos.y, width: layout.width, height: layout.height };
}

function canvasLabelBounds(ctx: CanvasRenderingContext2D): LabelBounds | null {
  const canvas = ctx.canvas as { width?: number; height?: number } | null | undefined;
  if (!canvas) return null;
  const width = canvas.width;
  const height = canvas.height;
  if (
    typeof width === 'number' &&
    Number.isFinite(width) &&
    width > 0 &&
    typeof height === 'number' &&
    Number.isFinite(height) &&
    height > 0
  ) {
    return { width, height };
  }
  return null;
}

function overlapArea(a: LabelRect, b: LabelRect, pad = 0): number {
  const x1 = Math.max(a.x, b.x - pad);
  const y1 = Math.max(a.y, b.y - pad);
  const x2 = Math.min(a.x + a.width, b.x + b.width + pad);
  const y2 = Math.min(a.y + a.height, b.y + b.height + pad);
  if (x2 <= x1 || y2 <= y1) return 0;
  return (x2 - x1) * (y2 - y1);
}

function drawPlacedGhostChip(
  ctx: CanvasRenderingContext2D,
  text: string,
  color: string,
  fontSize: number,
  anchor: LabelRect,
  bounds: LabelBounds | null,
  occupied: LabelRect[] | undefined,
  chip = true,
  emphasis = false,
  maxWidth?: number,
): LabelRect {
  const layout = layoutChip(ctx, text, fontSize, chip, bounds, maxWidth);
  const gap = 5;
  const candidates: Array<{ x: number; y: number }> = [
    { x: anchor.x, y: anchor.y - layout.height - gap },
    { x: anchor.x + anchor.width - layout.width, y: anchor.y - layout.height - gap },
    { x: anchor.x, y: anchor.y + anchor.height + gap },
    {
      x: anchor.x + anchor.width - layout.width,
      y: anchor.y + anchor.height + gap,
    },
    {
      x: anchor.x + anchor.width + gap,
      y: anchor.y + (anchor.height - layout.height) / 2,
    },
    {
      x: anchor.x - layout.width - gap,
      y: anchor.y + (anchor.height - layout.height) / 2,
    },
    {
      x: anchor.x + (anchor.width - layout.width) / 2,
      y: anchor.y - layout.height - gap,
    },
    {
      x: anchor.x + (anchor.width - layout.width) / 2,
      y: anchor.y + anchor.height + gap,
    },
  ];
  let bestPos = clampChipPosition(
    candidates[0].x,
    candidates[0].y,
    layout.width,
    layout.height,
    bounds,
  );
  let bestRect: LabelRect = {
    x: bestPos.x,
    y: bestPos.y,
    width: layout.width,
    height: layout.height,
  };
  let bestOverlap = Number.POSITIVE_INFINITY;
  for (const candidate of candidates) {
    const pos = clampChipPosition(
      candidate.x,
      candidate.y,
      layout.width,
      layout.height,
      bounds,
    );
    const rect: LabelRect = {
      x: pos.x,
      y: pos.y,
      width: layout.width,
      height: layout.height,
    };
    const overlap = occupied
      ? occupied.reduce((sum, item) => sum + overlapArea(rect, item, 3), 0)
      : 0;
    if (overlap < bestOverlap) {
      bestOverlap = overlap;
      bestPos = pos;
      bestRect = rect;
    }
  }
  renderChipLayout(
    ctx,
    layout,
    bestPos.x,
    bestPos.y,
    color,
    fontSize,
    chip,
    emphasis,
  );
  if (occupied) occupied.push(bestRect);
  return bestRect;
}

function drawDotCross(
  ctx: CanvasRenderingContext2D,
  x: number,
  y: number,
  color: string,
  radius = 6.5,
): void {
  const trace = () => {
    ctx.beginPath();
    ctx.moveTo(x - radius, y);
    ctx.lineTo(x + radius, y);
    ctx.moveTo(x, y - radius);
    ctx.lineTo(x, y + radius);
  };
  ctx.save();
  ctx.lineCap = 'round';
  trace();
  ctx.strokeStyle = 'rgba(0, 0, 0, 0.6)';
  ctx.lineWidth = 4.2;
  ctx.stroke();
  trace();
  ctx.strokeStyle = color;
  ctx.lineWidth = 1.9;
  ctx.stroke();
  ctx.beginPath();
  ctx.arc(x, y, 2.6, 0, Math.PI * 2);
  ctx.fillStyle = 'rgba(0, 0, 0, 0.55)';
  ctx.fill();
  ctx.beginPath();
  ctx.arc(x, y, 1.8, 0, Math.PI * 2);
  ctx.fillStyle = color;
  ctx.fill();
  ctx.restore();
}

function drawArrow(
  ctx: CanvasRenderingContext2D,
  cx: number,
  cy: number,
  angleDeg: number,
  length: number,
  color: string,
): void {
  const theta = angleDeg / RAD;
  const ux = Math.cos(theta);
  const uy = Math.sin(theta);
  const len = Math.max(length, 15);
  const tipX = cx + ux * len;
  const tipY = cy + uy * len;
  const head = Math.min(14, len * 0.45);
  const baseX = tipX - ux * head;
  const baseY = tipY - uy * head;
  const sideX = -uy * head * 0.45;
  const sideY = ux * head * 0.45;
  const traceShaft = () => {
    ctx.beginPath();
    ctx.moveTo(cx, cy);
    ctx.lineTo(baseX, baseY);
  };
  const traceHead = () => {
    ctx.beginPath();
    ctx.moveTo(tipX, tipY);
    ctx.lineTo(baseX + sideX, baseY + sideY);
    ctx.lineTo(baseX - sideX, baseY - sideY);
    ctx.closePath();
  };
  ctx.save();
  ctx.lineCap = 'round';
  ctx.lineJoin = 'round';
  traceShaft();
  ctx.strokeStyle = 'rgba(0, 0, 0, 0.55)';
  ctx.lineWidth = 4.4;
  ctx.stroke();
  traceHead();
  ctx.strokeStyle = 'rgba(0, 0, 0, 0.55)';
  ctx.lineWidth = 2;
  ctx.fillStyle = 'rgba(0, 0, 0, 0.55)';
  ctx.stroke();
  ctx.fill();
  traceShaft();
  ctx.strokeStyle = color;
  ctx.lineWidth = 2.2;
  ctx.stroke();
  traceHead();
  ctx.fillStyle = color;
  ctx.fill();
  ctx.restore();
}

function labelPosition(
  _ctx: CanvasRenderingContext2D,
  contour: readonly Point[],
  view: Viewport,
  fontSize: number,
): { x: number; yTop: number } {
  const box = boundingBox(contour);
  const left = box.minX * view.scale + view.tx;
  const top = box.minY * view.scale + view.ty;
  const bottom = box.maxY * view.scale + view.ty;
  const height = fontSize + 8;
  let yTop = top - height - 6;
  if (yTop < 4) yTop = bottom + 6;
  const x = left;
  return { x, yTop };
}

export function drawOnionMeasurement(
  ctx: CanvasRenderingContext2D,
  measurement: Measurement,
  view: Viewport,
  project: (x: number, y: number) => [number, number],
): void {
  if (measurement.contour.length < 2) return;
  const points = measurement.contour.map(([x, y]) => project(x, y));
  ctx.save();
  ctx.lineJoin = 'round';
  ctx.lineCap = 'round';
  ctx.setLineDash([5, 4]);
  ctx.beginPath();
  points.forEach(([x, y], index) => {
    if (index === 0) ctx.moveTo(x, y);
    else ctx.lineTo(x, y);
  });
  ctx.closePath();
  ctx.strokeStyle = 'rgba(0, 0, 0, 0.34)';
  ctx.lineWidth = 3;
  ctx.stroke();
  ctx.strokeStyle = 'rgba(191, 90, 242, 0.64)';
  ctx.lineWidth = 1.4;
  ctx.stroke();
  const cx = measurement.centroid[0] * view.scale + view.tx;
  const cy = measurement.centroid[1] * view.scale + view.ty;
  ctx.setLineDash([]);
  ctx.beginPath();
  ctx.arc(cx, cy, 2.7, 0, Math.PI * 2);
  ctx.fillStyle = 'rgba(0, 0, 0, 0.45)';
  ctx.fill();
  ctx.beginPath();
  ctx.arc(cx, cy, 1.8, 0, Math.PI * 2);
  ctx.fillStyle = 'rgba(191, 90, 242, 0.62)';
  ctx.fill();
  ctx.restore();
}

export function drawMeasurement(
  ctx: CanvasRenderingContext2D,
  measurement: Measurement,
  vertebra: string,
  selected: boolean,
  view: Viewport,
  labelMode: LabelMode,
  project: (x: number, y: number) => [number, number],
  hovered = false,
  bounds?: LabelBounds | null,
): LabelRect | null {
  if (measurement.contour.length < 2) return null;
  const isDraft = measurement.review_state === 'draft';
  const statusColor = isDraft ? C_DRAFT : C_CONFIRMED;
  const color = selected ? C_SELECTED : statusColor;
  const points = measurement.contour.map(([x, y]) => project(x, y));
  const cx = measurement.centroid[0] * view.scale + view.tx;
  const cy = measurement.centroid[1] * view.scale + view.ty;

  ctx.save();
  ctx.lineJoin = 'round';
  ctx.lineCap = 'round';
  ctx.beginPath();
  points.forEach(([x, y], index) => {
    if (index === 0) ctx.moveTo(x, y);
    else ctx.lineTo(x, y);
  });
  ctx.closePath();
  if (selected) {
    ctx.fillStyle = withAlpha(C_SELECTED, 0.08);
    ctx.fill();
  } else if (hovered) {
    ctx.fillStyle = withAlpha(statusColor, 0.05);
    ctx.fill();
  }
  if (selected) {
    ctx.strokeStyle = withAlpha(C_ACCENT, 0.42);
    ctx.lineWidth = 7;
    ctx.stroke();
  } else if (hovered) {
    ctx.strokeStyle = withAlpha(statusColor, 0.26);
    ctx.lineWidth = 6;
    ctx.stroke();
  }
  ctx.strokeStyle = STROKE_CASING;
  ctx.lineWidth = selected ? 4.4 : hovered ? 3.9 : 3.3;
  ctx.stroke();
  ctx.strokeStyle = color;
  ctx.lineWidth = selected ? STROKE_ACTIVE : hovered ? 2.05 : STROKE_NORMAL;
  ctx.stroke();
  ctx.restore();

  drawDotCross(ctx, cx, cy, color);

  const directionMissing =
    measurement.direction_status != null && measurement.direction_status !== 'measured';
  if (!directionMissing) {
    const length = Math.max(
      0.5 * Math.sqrt(Math.max(measurement.area_px2, 0)) * view.scale,
      16,
    );
    drawArrow(
      ctx,
      cx,
      cy,
      directedAngleDeg(measurement.angle_deg, measurement.sign),
      length,
      color,
    );
  }

  if (labelMode === 'off') return null;
  const full = selected || labelMode === 'full';
  let label: string;
  if (!full) {
    label = vertebra;
  } else if (directionMissing) {
    label = `${vertebra}  方向缺失`;
  } else {
    label = `${vertebra}  ${fmtSigned(measurement.angle_deg, 1)}°`;
    if (measurement.transform) {
      label += `  ×${measurement.transform.lam.toFixed(3)}`;
    }
  }
  const fontSize = full ? 12 : 11;
  const pos = labelPosition(ctx, measurement.contour, view, fontSize);
  return drawChip(
    ctx,
    pos.x,
    pos.yTop,
    label,
    color,
    fontSize,
    true,
    selected,
    bounds ?? canvasLabelBounds(ctx),
  );
}

export function drawCandidate(
  ctx: CanvasRenderingContext2D,
  candidate: Candidate,
  view: Viewport,
  project: (x: number, y: number) => [number, number],
): void {
  const geom = transformTemplateGeometry(candidate.template, candidate.transform);
  if (geom.contour.length < 2) return;
  const points = geom.contour.map(([x, y]) => project(x, y));
  const cx = geom.centroid[0] * view.scale + view.tx;
  const cy = geom.centroid[1] * view.scale + view.ty;
  const color = C_ACCENT;
  const transformStage = candidate.stage === 'transform';

  ctx.save();
  ctx.lineJoin = 'round';
  ctx.lineCap = 'round';
  ctx.beginPath();
  points.forEach(([x, y], index) => {
    if (index === 0) ctx.moveTo(x, y);
    else ctx.lineTo(x, y);
  });
  ctx.closePath();
  if (transformStage) {
    ctx.fillStyle = withAlpha(C_ACCENT, 0.1);
    ctx.fill();
    ctx.strokeStyle = withAlpha(C_ACCENT, 0.26);
    ctx.lineWidth = 7;
    ctx.stroke();
  }
  if (candidate.stage === 'place') ctx.setLineDash([7, 5]);
  ctx.strokeStyle = STROKE_CASING;
  ctx.lineWidth = transformStage ? 4.2 : 3.7;
  ctx.stroke();
  ctx.strokeStyle = color;
  ctx.lineWidth = transformStage ? STROKE_ACTIVE : 2.05;
  ctx.stroke();
  ctx.restore();

  // Endplate arc + endpoints.
  if (geom.endplate_points.length >= 2) {
    ctx.save();
    ctx.lineJoin = 'round';
    ctx.lineCap = 'round';
    ctx.beginPath();
    geom.endplate_points.forEach(([x, y], index) => {
      const [px, py] = project(x, y);
      if (index === 0) ctx.moveTo(px, py);
      else ctx.lineTo(px, py);
    });
    ctx.strokeStyle = STROKE_CASING;
    ctx.lineWidth = ENDPLATE_WIDTH + 2.4;
    ctx.stroke();
    ctx.strokeStyle = C_ORANGE;
    ctx.lineWidth = ENDPLATE_WIDTH;
    ctx.stroke();
    for (const endpoint of geom.endplate_endpoints ?? []) {
      const [px, py] = project(endpoint[0], endpoint[1]);
      ctx.beginPath();
      ctx.arc(px, py, 4.4, 0, Math.PI * 2);
      ctx.fillStyle = C_ORANGE;
      ctx.fill();
      ctx.strokeStyle = 'rgba(4, 6, 8, 0.82)';
      ctx.lineWidth = 1.6;
      ctx.stroke();
      ctx.beginPath();
      ctx.arc(px, py, 1.5, 0, Math.PI * 2);
      ctx.fillStyle = 'rgba(255, 255, 255, 0.75)';
      ctx.fill();
    }
    ctx.restore();
  }

  drawDotCross(ctx, cx, cy, color);

  const length = Math.max(0.5 * Math.sqrt(Math.max(geom.area_px2, 0)) * view.scale, 16);
  drawArrow(ctx, cx, cy, geom.directed_angle_deg, length, color);

  if (transformStage) {
    const handles = handlePositions(geom.contour, geom.centroid, candidate.transform.phi_deg);
    const rotate = project(handles.rotate[0], handles.rotate[1]);
    const scale = project(handles.scale[0], handles.scale[1]);
    ctx.save();
    ctx.lineCap = 'round';
    ctx.setLineDash([4, 4]);
    ctx.beginPath();
    ctx.moveTo(cx, cy);
    ctx.lineTo(rotate[0], rotate[1]);
    ctx.moveTo(cx, cy);
    ctx.lineTo(scale[0], scale[1]);
    ctx.strokeStyle = 'rgba(0, 0, 0, 0.4)';
    ctx.lineWidth = 3;
    ctx.stroke();
    ctx.strokeStyle = withAlpha(C_ACCENT, 0.55);
    ctx.lineWidth = 1.2;
    ctx.stroke();
    ctx.setLineDash([]);

    // Rotate handle (circle with dark border + center mark).
    ctx.beginPath();
    ctx.arc(rotate[0], rotate[1], HANDLE_RADIUS, 0, Math.PI * 2);
    ctx.fillStyle = C_ROTATE;
    ctx.fill();
    ctx.strokeStyle = 'rgba(4, 6, 8, 0.82)';
    ctx.lineWidth = 2;
    ctx.stroke();
    ctx.beginPath();
    ctx.arc(rotate[0], rotate[1], 2, 0, Math.PI * 2);
    ctx.fillStyle = 'rgba(255, 255, 255, 0.92)';
    ctx.fill();

    // Scale handle (rounded square with dark border + center mark).
    roundRectPath(ctx, scale[0] - 7.5, scale[1] - 7.5, 15, 15, 3.5);
    ctx.fillStyle = C_SCALE;
    ctx.fill();
    ctx.strokeStyle = 'rgba(4, 6, 8, 0.82)';
    ctx.lineWidth = 2;
    ctx.stroke();
    ctx.beginPath();
    ctx.arc(scale[0], scale[1], 2, 0, Math.PI * 2);
    ctx.fillStyle = 'rgba(255, 255, 255, 0.92)';
    ctx.fill();
    ctx.restore();

    drawChip(ctx, rotate[0] + 12, rotate[1] - 22, '旋转 R', C_ROTATE, 10.5);
    drawChip(ctx, scale[0] + 12, scale[1] - 9, '缩放 S', C_SCALE, 10.5);
  }

  const label = `${candidate.vertebra}  ×${candidate.transform.lam.toFixed(3)}  ${fmtSigned(
    wrapDeg(candidate.template.angle_deg + candidate.transform.phi_deg),
    1,
  )}°`;
  const pos = labelPosition(ctx, geom.contour, view, 12);
  drawChip(ctx, pos.x, pos.yTop, label, color, 12, true, true);
}

export function drawTemplateDraft(
  ctx: CanvasRenderingContext2D,
  draft: TemplateDraft,
  view: Viewport,
  project: (x: number, y: number) => [number, number],
  cursorScreen: { x: number; y: number } | null,
): void {
  const contour = draft.contour;
  if (contour.length === 0) return;
  const geo = buildTemplateDraftGeometry(draft);
  const color = C_ROTATE;
  const orange = C_ORANGE;
  const points = contour.map((point) => project(point[0], point[1]));
  const cursorImage: Point | null = cursorScreen
    ? [
        (cursorScreen.x - view.tx) / view.scale,
        (cursorScreen.y - view.ty) / view.scale,
      ]
    : null;
  const tolerance = 14 / Math.max(view.scale, 1e-6);
  const hover = cursorImage ? nearestVertexIndex(contour, cursorImage) : null;
  const hoverIndex = hover && hover.distance <= tolerance ? hover.index : -1;
  const nearFirst =
    !draft.closed &&
    contour.length >= 3 &&
    cursorImage !== null &&
    Math.hypot(
      cursorImage[0] - contour[0][0],
      cursorImage[1] - contour[0][1],
    ) <= tolerance;

  ctx.save();
  ctx.lineJoin = 'round';
  ctx.lineCap = 'round';
  if (draft.closed && points.length >= 3) {
    ctx.beginPath();
    points.forEach(([x, y], index) => {
      if (index === 0) ctx.moveTo(x, y);
      else ctx.lineTo(x, y);
    });
    ctx.closePath();
    ctx.fillStyle = withAlpha(color, 0.07);
    ctx.fill();
    ctx.strokeStyle = STROKE_CASING;
    ctx.lineWidth = 4;
    ctx.stroke();
    ctx.strokeStyle = color;
    ctx.lineWidth = STROKE_ACTIVE;
    ctx.stroke();
  } else {
    ctx.beginPath();
    points.forEach(([x, y], index) => {
      if (index === 0) ctx.moveTo(x, y);
      else ctx.lineTo(x, y);
    });
    ctx.strokeStyle = STROKE_CASING;
    ctx.lineWidth = 3.6;
    ctx.stroke();
    ctx.strokeStyle = color;
    ctx.lineWidth = 2.05;
    ctx.stroke();
  }
  ctx.restore();

  // Rubber band while drawing the contour.
  if (!draft.closed && cursorScreen && points.length > 0) {
    const last = points[points.length - 1];
    ctx.save();
    ctx.setLineDash([5, 4]);
    ctx.beginPath();
    ctx.moveTo(last[0], last[1]);
    ctx.lineTo(cursorScreen.x, cursorScreen.y);
    ctx.strokeStyle = 'rgba(0, 0, 0, 0.4)';
    ctx.lineWidth = 3;
    ctx.stroke();
    ctx.beginPath();
    ctx.moveTo(last[0], last[1]);
    ctx.lineTo(cursorScreen.x, cursorScreen.y);
    ctx.strokeStyle = withAlpha(color, 0.85);
    ctx.lineWidth = 1.4;
    ctx.stroke();
    ctx.setLineDash([]);
    ctx.beginPath();
    ctx.arc(cursorScreen.x, cursorScreen.y, 3.8, 0, Math.PI * 2);
    ctx.fillStyle = 'rgba(0, 0, 0, 0.5)';
    ctx.fill();
    ctx.beginPath();
    ctx.arc(cursorScreen.x, cursorScreen.y, 3.1, 0, Math.PI * 2);
    ctx.fillStyle = withAlpha(color, 0.95);
    ctx.fill();
    ctx.restore();
  }

  // Vertices.
  points.forEach(([sx, sy], index) => {
    const endpoint = draft.arcStart === index || draft.arcEnd === index;
    const radius = endpoint ? 5.2 : index === 0 ? 4.2 : 3.6;
    ctx.save();
    ctx.beginPath();
    ctx.arc(sx, sy, radius, 0, Math.PI * 2);
    ctx.fillStyle = endpoint
      ? orange
      : hoverIndex === index
        ? '#ffffff'
        : color;
    ctx.fill();
    ctx.strokeStyle = 'rgba(4, 6, 8, 0.9)';
    ctx.lineWidth = 1.6;
    ctx.stroke();
    if (hoverIndex === index && !endpoint) {
      ctx.beginPath();
      ctx.arc(sx, sy, radius + 4, 0, Math.PI * 2);
      ctx.strokeStyle = 'rgba(4, 6, 8, 0.5)';
      ctx.lineWidth = 3.4;
      ctx.stroke();
      ctx.beginPath();
      ctx.arc(sx, sy, radius + 4, 0, Math.PI * 2);
      ctx.strokeStyle = withAlpha(orange, 0.95);
      ctx.lineWidth = 1.8;
      ctx.stroke();
    }
    ctx.restore();
  });

  if (nearFirst) {
    const [fx, fy] = points[0];
    ctx.save();
    ctx.beginPath();
    ctx.arc(fx, fy, 10, 0, Math.PI * 2);
    ctx.strokeStyle = 'rgba(4, 6, 8, 0.45)';
    ctx.lineWidth = 3.6;
    ctx.stroke();
    ctx.beginPath();
    ctx.arc(fx, fy, 10, 0, Math.PI * 2);
    ctx.strokeStyle = orange;
    ctx.lineWidth = 2;
    ctx.stroke();
    ctx.restore();
    drawChip(ctx, fx + 14, fy - 24, '点击闭合', orange, 11);
  }

  // Highlighted endplate arc + fitted line.
  if (geo.arc) {
    const arcScreen = geo.arc.points.map((point) => project(point[0], point[1]));
    if (arcScreen.length >= 2) {
      ctx.save();
      ctx.beginPath();
      arcScreen.forEach(([x, y], index) => {
        if (index === 0) ctx.moveTo(x, y);
        else ctx.lineTo(x, y);
      });
      ctx.lineJoin = 'round';
      ctx.lineCap = 'round';
      ctx.strokeStyle = STROKE_CASING;
      ctx.lineWidth = ENDPLATE_WIDTH + 2.4;
      ctx.stroke();
      ctx.strokeStyle = orange;
      ctx.lineWidth = ENDPLATE_WIDTH;
      ctx.stroke();
      ctx.restore();
    }
    // Fitted line through arc center.
    const theta = (geo.arc.angle_deg * Math.PI) / 180;
    const ux = Math.cos(theta);
    const uy = Math.sin(theta);
    const half = Math.max(geo.arc.span_px * 0.85, 70);
    const a = project(
      geo.arc.center[0] - ux * half,
      geo.arc.center[1] - uy * half,
    );
    const b = project(
      geo.arc.center[0] + ux * half,
      geo.arc.center[1] + uy * half,
    );
    ctx.save();
    ctx.setLineDash([6, 5]);
    ctx.beginPath();
    ctx.moveTo(a[0], a[1]);
    ctx.lineTo(b[0], b[1]);
    ctx.strokeStyle = 'rgba(0, 0, 0, 0.32)';
    ctx.lineWidth = 2.8;
    ctx.stroke();
    ctx.beginPath();
    ctx.moveTo(a[0], a[1]);
    ctx.lineTo(b[0], b[1]);
    ctx.strokeStyle = withAlpha(orange, 0.78);
    ctx.lineWidth = 1.3;
    ctx.stroke();
    ctx.restore();
  }

  if (geo.centroid && draft.closed) {
    const [cx, cy] = project(geo.centroid[0], geo.centroid[1]);
    drawDotCross(ctx, cx, cy, C_SELECTED);
    if (geo.angle_deg !== null && geo.directed_angle_deg !== null) {
      const length = Math.max(
        0.5 * Math.sqrt(Math.max(geo.area_px2, 0)) * view.scale,
        18,
      );
      drawArrow(ctx, cx, cy, geo.directed_angle_deg, length, C_ACCENT);
    }
  }

  if (draft.stage === 'endplate' && draft.arcStart !== null) {
    const start = points[draft.arcStart];
    if (start) {
      drawChip(ctx, start[0] + 10, start[1] - 24, '上终板起点', orange, 10);
    }
  }

  let label = `${draft.vertebra} · `;
  if (!draft.closed) {
    label += `轮廓 ${contour.length} 点`;
  } else if (geo.angle_deg !== null) {
    label += `${fmtSigned(geo.angle_deg, 1)}° · ${Math.round(geo.area_px2)} px²`;
    if (draft.arcLong) label += ' · 长弧';
  } else {
    label += `轮廓 ${contour.length} 点 · 选择上终板两端点`;
  }
  const pos = labelPosition(ctx, contour, view, 12);
  drawChip(ctx, pos.x, pos.yTop, label, color, 12);
}


export interface AgentGhostDrawOptions {
  /** Image-space fallback anchor (e.g. existing missing record anchor). */
  anchor?: [number, number] | null;
  /** Canvas viewport in CSS pixels used to clamp ghost labels. */
  bounds?: LabelBounds | null;
  /** Rects already occupied by manual labels / earlier ghost labels. */
  occupied?: LabelRect[];
  /** Shorten locate chips when several candidates share the frame. */
  compactLabel?: boolean;
}

const C_GHOST_CANDIDATE = '#bf5af2';
const C_GHOST_DRAFT = '#ffd60a';
const C_GHOST_MISSING = '#ff9f0a';
const C_GHOST_CONFLICT = '#ff453a';

function ghostAngleText(angle: number): string {
  const rounded = Number(angle.toFixed(1));
  return `${Object.is(rounded, -0) ? 0 : rounded}°`;
}

function ghostActionVerb(action: string | null | undefined): string {
  if (action === 'fit') return '拟合';
  if (action === 'transform') return '调整';
  if (action === 'locate') return '定位';
  if (action === 'observe_vertebra' || action === 'observe_frame') return '放置';
  if (action === 'propose' || action === 'track') return '放置';
  return '候选';
}

function sameGhostTransform(
  a: { cx: number; cy: number; lam: number; phi_deg: number },
  b: { cx: number; cy: number; lam: number; phi_deg: number },
): boolean {
  return (
    Math.abs(a.cx - b.cx) < 0.5 &&
    Math.abs(a.cy - b.cy) < 0.5 &&
    Math.abs(a.lam - b.lam) < 0.005 &&
    Math.abs(a.phi_deg - b.phi_deg) < 0.05
  );
}

function traceProjectedContour(
  ctx: CanvasRenderingContext2D,
  points: readonly Point[],
  close: boolean,
): void {
  ctx.beginPath();
  points.forEach(([x, y], index) => {
    if (index === 0) ctx.moveTo(x, y);
    else ctx.lineTo(x, y);
  });
  if (close) ctx.closePath();
}

export function drawAgentGhost(
  ctx: CanvasRenderingContext2D,
  ghost: AgentGhost,
  template: TemplateVariant | null,
  _view: Viewport,
  project: (x: number, y: number) => [number, number],
  options: AgentGhostDrawOptions = {},
): void {
  const bounds = options.bounds ?? canvasLabelBounds(ctx);
  const occupied = options.occupied;
  const compactLabel = options.compactLabel === true;
  const transform = ghost.transform;
  const geom =
    transform && template
      ? transformTemplateGeometry(template, {
          cx: transform.cx,
          cy: transform.cy,
          lam: transform.lam,
          phi_deg: transform.phi_deg,
        })
      : null;
  const fallbackPoint = transform
    ? ([transform.cx, transform.cy] as Point)
    : options.anchor ?? null;
  const fallbackPos = fallbackPoint ? project(fallbackPoint[0], fallbackPoint[1]) : null;

  if (ghost.state === 'missing') {
    if (!fallbackPos) return;
    const [x, y] = fallbackPos;
    const radius = 22;
    ctx.save();
    ctx.lineCap = 'round';
    ctx.setLineDash([5, 4]);
    ctx.beginPath();
    ctx.arc(x, y, radius, 0, Math.PI * 2);
    ctx.strokeStyle = STROKE_CASING;
    ctx.lineWidth = 4.4;
    ctx.stroke();
    ctx.beginPath();
    ctx.arc(x, y, radius, 0, Math.PI * 2);
    ctx.strokeStyle = C_GHOST_MISSING;
    ctx.lineWidth = 2;
    ctx.stroke();
    ctx.setLineDash([]);
    const arm = radius * 0.46;
    const traceCross = () => {
      ctx.beginPath();
      ctx.moveTo(x - arm, y - arm);
      ctx.lineTo(x + arm, y + arm);
      ctx.moveTo(x + arm, y - arm);
      ctx.lineTo(x - arm, y + arm);
    };
    traceCross();
    ctx.strokeStyle = STROKE_CASING;
    ctx.lineWidth = 4;
    ctx.stroke();
    traceCross();
    ctx.strokeStyle = C_GHOST_MISSING;
    ctx.lineWidth = 1.9;
    ctx.stroke();
    ctx.restore();
    const concise = conciseGhostReason(ghost.reason);
    const reason = concise ? ` · ${concise}` : '';
    drawPlacedGhostChip(
      ctx,
      `AI 缺失 · ${ghost.vertebra}${reason}`,
      C_GHOST_MISSING,
      11,
      { x: x - radius, y: y - radius, width: radius * 2, height: radius * 2 },
      bounds,
      occupied,
      true,
      false,
      320,
    );
    return;
  }

  const color =
    ghost.state === 'draft'
      ? C_GHOST_DRAFT
      : ghost.state === 'conflict'
        ? C_GHOST_CONFLICT
        : C_GHOST_CANDIDATE;

  if (geom && geom.contour.length >= 2) {
    const points = geom.contour.map(([x, y]) => project(x, y));
    const [cx, cy] = project(geom.centroid[0], geom.centroid[1]);
    const xs = points.map(([x]) => x);
    const ys = points.map(([, y]) => y);
    const anchorBox: LabelRect = {
      x: Math.min(...xs),
      y: Math.min(...ys),
      width: Math.max(1, Math.max(...xs) - Math.min(...xs)),
      height: Math.max(1, Math.max(...ys) - Math.min(...ys)),
    };

    ctx.save();
    ctx.lineJoin = 'round';
    ctx.lineCap = 'round';
    traceProjectedContour(ctx, points, true);
    ctx.fillStyle = withAlpha(color, ghost.state === 'conflict' ? 0.07 : 0.045);
    ctx.fill();
    ctx.setLineDash(ghost.state === 'conflict' ? [3, 3] : [6, 4]);
    ctx.strokeStyle = STROKE_CASING;
    ctx.lineWidth = 3.2;
    ctx.stroke();
    traceProjectedContour(ctx, points, true);
    ctx.strokeStyle = withAlpha(color, 0.92);
    ctx.lineWidth = ghost.state === 'draft' ? 2.1 : 1.8;
    ctx.stroke();
    ctx.setLineDash([]);
    ctx.restore();

    if (geom.endplate_points.length >= 2) {
      const endplate = geom.endplate_points.map(([x, y]) => project(x, y));
      ctx.save();
      ctx.lineJoin = 'round';
      ctx.lineCap = 'round';
      traceProjectedContour(ctx, endplate, false);
      ctx.strokeStyle = STROKE_CASING;
      ctx.lineWidth = 3.4;
      ctx.stroke();
      traceProjectedContour(ctx, endplate, false);
      ctx.strokeStyle = withAlpha(color, 0.88);
      ctx.lineWidth = 2;
      ctx.stroke();
      ctx.restore();
    }

    if (ghost.state === 'candidate' && ghost.beforeTransform && transform) {
      if (!sameGhostTransform(ghost.beforeTransform, transform)) {
        const beforePos = project(
          ghost.beforeTransform.cx,
          ghost.beforeTransform.cy,
        );
        ctx.save();
        ctx.setLineDash([4, 3]);
        ctx.beginPath();
        ctx.moveTo(beforePos[0], beforePos[1]);
        ctx.lineTo(cx, cy);
        ctx.strokeStyle = STROKE_CASING;
        ctx.lineWidth = 2.4;
        ctx.stroke();
        ctx.beginPath();
        ctx.moveTo(beforePos[0], beforePos[1]);
        ctx.lineTo(cx, cy);
        ctx.strokeStyle = withAlpha(color, 0.8);
        ctx.lineWidth = 1.3;
        ctx.stroke();
        ctx.setLineDash([]);
        ctx.beginPath();
        ctx.arc(beforePos[0], beforePos[1], 3.2, 0, Math.PI * 2);
        ctx.strokeStyle = withAlpha(color, 0.85);
        ctx.lineWidth = 1.5;
        ctx.stroke();
        ctx.restore();
      }
    }

    drawDotCross(ctx, cx, cy, color);

    let label: string;
    if (ghost.state === 'draft') {
      label = `AI 草稿 · ${ghost.vertebra}`;
    } else if (ghost.state === 'conflict') {
      const reason = conciseGhostReason(ghost.reason);
      label = `AI 冲突 · ${ghost.vertebra}${reason ? ` · ${reason}` : ''}`;
    } else {
      const angle = transform?.angle_deg ?? transform?.phi_deg ?? 0;
      const lam = transform?.lam ?? 1;
      const parts = compactLabel
        ? [`AI ${ghost.vertebra}`, `· ${ghostActionVerb(ghost.action)}`]
        : [
            `AI ${ghost.vertebra}`,
            `×${lam.toFixed(2)}`,
            ghostAngleText(angle),
            `· ${ghostActionVerb(ghost.action)}`,
          ];
      label = parts.join(' ');
    }
    drawPlacedGhostChip(
      ctx,
      label,
      color,
      12,
      anchorBox,
      bounds,
      occupied,
      true,
      ghost.state === 'candidate',
      320,
    );
    return;
  }

  if (!fallbackPos) return;
  const [px, py] = fallbackPos;
  if (ghost.state === 'conflict') {
    ctx.save();
    ctx.setLineDash([4, 3]);
    ctx.beginPath();
    ctx.arc(px, py, 20, 0, Math.PI * 2);
    ctx.strokeStyle = withAlpha(color, 0.9);
    ctx.lineWidth = 2;
    ctx.stroke();
    ctx.restore();
  }
  drawDotCross(ctx, px, py, color);
  let fallbackLabel: string;
  if (ghost.state === 'draft') {
    fallbackLabel = `AI 草稿 · ${ghost.vertebra}`;
  } else if (ghost.state === 'conflict') {
    const reason = conciseGhostReason(ghost.reason);
    fallbackLabel = `AI 冲突 · ${ghost.vertebra}${reason ? ` · ${reason}` : ''}`;
  } else {
    const angle = transform?.angle_deg ?? transform?.phi_deg ?? 0;
    const lam = transform?.lam ?? 1;
    fallbackLabel = compactLabel
      ? `AI ${ghost.vertebra} · ${ghostActionVerb(ghost.action)}`
      : `AI ${ghost.vertebra} ×${lam.toFixed(2)} ${ghostAngleText(angle)} · ${ghostActionVerb(ghost.action)}`;
  }
  drawPlacedGhostChip(
    ctx,
    fallbackLabel,
    color,
    11.5,
    { x: px - 10, y: py - 10, width: 20, height: 20 },
    bounds,
    occupied,
    true,
    false,
    320,
  );
}

export type AdjustDrawState = 'active' | 'paused' | 'pausing' | 'done';

export interface AdjustDrawModel {
  vertebra: string;
  state: AdjustDrawState;
  /** 0..1 animation phase for the breathing highlight (ignored when paused/done). */
  phase?: number;
  previewTransform?: AdjustTransform | null;
  beforeTransform?: AdjustTransform | null;
  template?: TemplateVariant | null;
  measurement?: Measurement | null;
  action?: string | null;
}

export interface AdjustDrawOptions {
  bounds?: LabelBounds | null;
  occupied?: LabelRect[];
  label?: string;
}

const C_ADJUST_ACTIVE = '#38bdf8';
const C_ADJUST_PAUSED = '#ffb020';
const C_ADJUST_DONE = '#30d158';

function adjustLabelFor(model: AdjustDrawModel): string {
  if (model.state === 'done') return `AI 调整完成 · ${model.vertebra}`;
  if (model.state === 'paused') return `AI 已暂停 · ${model.vertebra}`;
  if (model.state === 'pausing') return `AI 暂停中 · ${model.vertebra}`;
  return `AI 调整中 · ${model.vertebra}`;
}

function mapTransform(t: AdjustTransform): {
  cx: number;
  cy: number;
  lam: number;
  phi_deg: number;
} {
  return { cx: t.cx, cy: t.cy, lam: t.lam, phi_deg: t.phi_deg };
}

function sameAdjustTransform(a: AdjustTransform, b: AdjustTransform): boolean {
  return (
    Math.abs(a.cx - b.cx) < 0.25 &&
    Math.abs(a.cy - b.cy) < 0.25 &&
    Math.abs(a.lam - b.lam) < 0.0025 &&
    Math.abs(a.phi_deg - b.phi_deg) < 0.15
  );
}

/**
 * Draw the active adjust target: a low-alpha breathing halo, a dashed live
 * contour (preview transform when available, otherwise the original draft),
 * and a compact status chip. Never fills enough to hide the endplate.
 */
export function drawAdjustHighlight(
  ctx: CanvasRenderingContext2D,
  model: AdjustDrawModel,
  _view: Viewport,
  project: (x: number, y: number) => [number, number],
  options: AdjustDrawOptions = {},
): LabelRect | null {
  const bounds = options.bounds ?? canvasLabelBounds(ctx);
  const occupied = options.occupied;
  const state = model.state;
  const color =
    state === 'done'
      ? C_ADJUST_DONE
      : state === 'paused' || state === 'pausing'
        ? C_ADJUST_PAUSED
        : C_ADJUST_ACTIVE;
  const phase = Number.isFinite(model.phase) ? model.phase ?? 0 : 0;
  const pulse =
    state === 'active' || state === 'pausing'
      ? 0.5 + 0.5 * Math.sin(phase * Math.PI * 2)
      : 0;

  let contour: Point[] | null = null;
  let centroid: Point | null = null;
  let endplate: Point[] = [];
  if (
    model.previewTransform &&
    model.template &&
    model.template.contour.length >= 2
  ) {
    const geom = transformTemplateGeometry(
      model.template,
      mapTransform(model.previewTransform),
    );
    if (geom.contour.length >= 2) {
      contour = geom.contour;
      centroid = geom.centroid;
      endplate = geom.endplate_points;
    }
  }
  if (!contour && model.measurement && model.measurement.contour.length >= 2) {
    contour = model.measurement.contour;
    centroid = model.measurement.centroid;
  }
  if (!contour || !centroid) return null;

  const points = contour.map(([x, y]) => project(x, y));
  const [cx, cy] = project(centroid[0], centroid[1]);
  const xs = points.map(([x]) => x);
  const ys = points.map(([, y]) => y);
  const minX = Math.min(...xs);
  const maxX = Math.max(...xs);
  const minY = Math.min(...ys);
  const maxY = Math.max(...ys);
  const anchorBox: LabelRect = {
    x: minX,
    y: minY,
    width: Math.max(1, maxX - minX),
    height: Math.max(1, maxY - minY),
  };

  // Optional "before" outline when an adjust/fit preview moved the contour.
  if (
    model.beforeTransform &&
    model.previewTransform &&
    model.template &&
    model.template.contour.length >= 2 &&
    !sameAdjustTransform(model.beforeTransform, model.previewTransform)
  ) {
    const beforeGeom = transformTemplateGeometry(
      model.template,
      mapTransform(model.beforeTransform),
    );
    if (beforeGeom.contour.length >= 2) {
      const beforePoints = beforeGeom.contour.map(([x, y]) => project(x, y));
      const [bx, by] = project(
        beforeGeom.centroid[0],
        beforeGeom.centroid[1],
      );
      ctx.save();
      ctx.lineJoin = 'round';
      ctx.lineCap = 'round';
      ctx.setLineDash([4, 4]);
      traceProjectedContour(ctx, beforePoints, true);
      ctx.strokeStyle = withAlpha(color, 0.28);
      ctx.lineWidth = 1.4;
      ctx.stroke();
      ctx.setLineDash([]);
      ctx.beginPath();
      ctx.moveTo(bx, by);
      ctx.lineTo(cx, cy);
      ctx.strokeStyle = withAlpha(color, 0.42);
      ctx.lineWidth = 1.2;
      ctx.stroke();
      ctx.beginPath();
      ctx.arc(bx, by, 2.8, 0, Math.PI * 2);
      ctx.strokeStyle = withAlpha(color, 0.55);
      ctx.lineWidth = 1.2;
      ctx.stroke();
      ctx.restore();
    }
  }

  ctx.save();
  ctx.lineJoin = 'round';
  ctx.lineCap = 'round';
  if (state === 'done') {
    ctx.beginPath();
    points.forEach(([x, y], index) => {
      if (index === 0) ctx.moveTo(x, y);
      else ctx.lineTo(x, y);
    });
    ctx.closePath();
    ctx.fillStyle = withAlpha(color, 0.06);
    ctx.fill();
    const haloWidth = 12 + Math.max(0, Math.min(1, phase)) * 6;
    ctx.strokeStyle = withAlpha(color, 0.2);
    ctx.lineWidth = haloWidth;
    ctx.stroke();
    ctx.strokeStyle = withAlpha(color, 0.9);
    ctx.lineWidth = 2.1;
    ctx.stroke();
  } else {
    ctx.beginPath();
    points.forEach(([x, y], index) => {
      if (index === 0) ctx.moveTo(x, y);
      else ctx.lineTo(x, y);
    });
    ctx.closePath();
    ctx.fillStyle = withAlpha(color, state === 'active' ? 0.035 : 0.02);
    ctx.fill();
    const glowAlpha =
      state === 'active'
        ? 0.09 + 0.1 * pulse
        : state === 'pausing'
          ? 0.1
          : 0.08;
    const glowWidth =
      state === 'active'
        ? 14 + 8 * pulse
        : state === 'pausing'
          ? 13
          : 11;
    ctx.strokeStyle = withAlpha(color, glowAlpha);
    ctx.lineWidth = glowWidth;
    ctx.stroke();
    ctx.strokeStyle = withAlpha(
      color,
      state === 'active' ? 0.32 + 0.22 * pulse : 0.3,
    );
    ctx.lineWidth = state === 'active' ? 5 + 1.5 * pulse : 4.5;
    ctx.stroke();
    ctx.setLineDash([8, 6]);
    if (typeof ctx.lineDashOffset === 'number') {
      ctx.lineDashOffset = state === 'active' ? -phase * 26 : 0;
    }
    ctx.strokeStyle = withAlpha(color, state === 'active' ? 0.96 : 0.82);
    ctx.lineWidth = 2.1;
    ctx.stroke();
    ctx.setLineDash([]);
    if (typeof ctx.lineDashOffset === 'number') ctx.lineDashOffset = 0;
  }
  ctx.restore();

  if (endplate.length >= 2) {
    const endplateScreen = endplate.map(([x, y]) => project(x, y));
    ctx.save();
    ctx.lineJoin = 'round';
    ctx.lineCap = 'round';
    traceProjectedContour(ctx, endplateScreen, false);
    ctx.strokeStyle = withAlpha(color, state === 'active' ? 0.45 + 0.25 * pulse : 0.42);
    ctx.lineWidth = 3.4;
    ctx.stroke();
    traceProjectedContour(ctx, endplateScreen, false);
    ctx.strokeStyle = withAlpha(color, 0.95);
    ctx.lineWidth = 1.5;
    ctx.stroke();
    ctx.restore();
  }

  drawDotCross(ctx, cx, cy, color, 5.4);

  const label = options.label ?? adjustLabelFor(model);
  return drawPlacedGhostChip(
    ctx,
    label,
    color,
    12,
    anchorBox,
    bounds,
    occupied,
    true,
    state === 'active',
    320,
  );
}
