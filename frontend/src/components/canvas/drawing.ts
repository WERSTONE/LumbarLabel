import type { Measurement, Point } from '../../api/types';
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

function drawChip(
  ctx: CanvasRenderingContext2D,
  x: number,
  yTop: number,
  text: string,
  color: string,
  fontSize: number,
  chip = true,
): void {
  ctx.save();
  ctx.font = `600 ${fontSize}px ${FONT_STACK}`;
  ctx.textBaseline = 'middle';
  const padX = 5;
  const height = fontSize + 8;
  const width = ctx.measureText(text).width + padX * 2;
  if (chip) {
    roundRectPath(ctx, x, yTop, width, height, 4);
    ctx.fillStyle = 'rgba(7, 11, 16, 0.82)';
    ctx.fill();
    ctx.strokeStyle = withAlpha(color, 0.42);
    ctx.lineWidth = 1;
    ctx.stroke();
  } else {
    ctx.fillStyle = 'rgba(0, 0, 0, 0.75)';
    ctx.fillText(text, x + padX + 1, yTop + height / 2 + 1.5);
  }
  ctx.fillStyle = color;
  ctx.fillText(text, x + padX, yTop + height / 2 + 0.5);
  ctx.restore();
}

function drawDotCross(
  ctx: CanvasRenderingContext2D,
  x: number,
  y: number,
  color: string,
  radius = 6.5,
): void {
  ctx.save();
  ctx.strokeStyle = color;
  ctx.lineWidth = 1.8;
  ctx.lineCap = 'round';
  ctx.beginPath();
  ctx.moveTo(x - radius, y);
  ctx.lineTo(x + radius, y);
  ctx.moveTo(x, y - radius);
  ctx.lineTo(x, y + radius);
  ctx.stroke();
  ctx.fillStyle = color;
  ctx.beginPath();
  ctx.arc(x, y, 1.7, 0, Math.PI * 2);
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
  ctx.save();
  ctx.strokeStyle = color;
  ctx.fillStyle = color;
  ctx.lineWidth = 2.2;
  ctx.lineCap = 'round';
  ctx.beginPath();
  ctx.moveTo(cx, cy);
  ctx.lineTo(baseX, baseY);
  ctx.stroke();
  ctx.beginPath();
  ctx.moveTo(tipX, tipY);
  ctx.lineTo(baseX + sideX, baseY + sideY);
  ctx.lineTo(baseX - sideX, baseY - sideY);
  ctx.closePath();
  ctx.fill();
  ctx.restore();
}

function labelPosition(
  ctx: CanvasRenderingContext2D,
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
  let x = left;
  const maxWidth = Math.max(40, ctx.canvas.width); // rough guard; clipped by canvas anyway
  if (x > maxWidth) x = maxWidth - 1;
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
  ctx.strokeStyle = 'rgba(191, 90, 242, 0.58)';
  ctx.lineWidth = 1.35;
  ctx.setLineDash([5, 4]);
  ctx.beginPath();
  points.forEach(([x, y], index) => {
    if (index === 0) ctx.moveTo(x, y);
    else ctx.lineTo(x, y);
  });
  ctx.closePath();
  ctx.stroke();
  const cx = measurement.centroid[0] * view.scale + view.tx;
  const cy = measurement.centroid[1] * view.scale + view.ty;
  ctx.setLineDash([]);
  ctx.fillStyle = 'rgba(191, 90, 242, 0.55)';
  ctx.beginPath();
  ctx.arc(cx, cy, 1.8, 0, Math.PI * 2);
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
): void {
  if (measurement.contour.length < 2) return;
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
    ctx.fillStyle = withAlpha(C_SELECTED, 0.07);
    ctx.fill();
    ctx.strokeStyle = withAlpha(C_ACCENT, 0.42);
    ctx.lineWidth = 7;
    ctx.stroke();
  }
  ctx.strokeStyle = color;
  ctx.lineWidth = selected ? 2.4 : 1.7;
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

  if (labelMode === 'off') return;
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
  drawChip(ctx, pos.x, pos.yTop, label, color, fontSize);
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

  ctx.save();
  ctx.lineJoin = 'round';
  ctx.lineCap = 'round';
  ctx.beginPath();
  points.forEach(([x, y], index) => {
    if (index === 0) ctx.moveTo(x, y);
    else ctx.lineTo(x, y);
  });
  ctx.closePath();
  if (candidate.stage === 'transform') {
    ctx.fillStyle = withAlpha(C_ACCENT, 0.09);
    ctx.fill();
  }
  ctx.strokeStyle = color;
  ctx.lineWidth = candidate.stage === 'transform' ? 2.2 : 2;
  if (candidate.stage === 'place') ctx.setLineDash([7, 5]);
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
    ctx.strokeStyle = C_ORANGE;
    ctx.lineWidth = 4;
    ctx.stroke();
    for (const endpoint of geom.endplate_endpoints ?? []) {
      const [px, py] = project(endpoint[0], endpoint[1]);
      ctx.beginPath();
      ctx.arc(px, py, 4, 0, Math.PI * 2);
      ctx.fillStyle = C_ORANGE;
      ctx.fill();
      ctx.strokeStyle = '#0b0c0d';
      ctx.lineWidth = 1.4;
      ctx.stroke();
    }
    ctx.restore();
  }

  drawDotCross(ctx, cx, cy, color);

  const length = Math.max(0.5 * Math.sqrt(Math.max(geom.area_px2, 0)) * view.scale, 16);
  drawArrow(ctx, cx, cy, geom.directed_angle_deg, length, color);

  if (candidate.stage === 'transform') {
    const handles = handlePositions(geom.contour, geom.centroid, candidate.transform.phi_deg);
    const rotate = project(handles.rotate[0], handles.rotate[1]);
    const scale = project(handles.scale[0], handles.scale[1]);
    ctx.save();
    ctx.strokeStyle = withAlpha(C_ACCENT, 0.65);
    ctx.lineWidth = 1.2;
    ctx.setLineDash([4, 4]);
    ctx.beginPath();
    ctx.moveTo(cx, cy);
    ctx.lineTo(rotate[0], rotate[1]);
    ctx.moveTo(cx, cy);
    ctx.lineTo(scale[0], scale[1]);
    ctx.stroke();
    ctx.setLineDash([]);
    // Rotate handle (circle).
    ctx.beginPath();
    ctx.arc(rotate[0], rotate[1], 7.5, 0, Math.PI * 2);
    ctx.fillStyle = C_ROTATE;
    ctx.fill();
    ctx.strokeStyle = '#0b0c0d';
    ctx.lineWidth = 1.5;
    ctx.stroke();
    // Scale handle (square).
    ctx.fillStyle = C_SCALE;
    ctx.fillRect(scale[0] - 7, scale[1] - 7, 14, 14);
    ctx.strokeStyle = '#0b0c0d';
    ctx.strokeRect(scale[0] - 7, scale[1] - 7, 14, 14);
    ctx.restore();

    drawChip(ctx, rotate[0] + 11, rotate[1] - 20, '旋转 R', C_ROTATE, 11, false);
    drawChip(ctx, scale[0] + 12, scale[1] - 7, '缩放 S', C_SCALE, 11, false);
  }

  const label = `${candidate.vertebra}  ×${candidate.transform.lam.toFixed(3)}  ${fmtSigned(
    wrapDeg(candidate.template.angle_deg + candidate.transform.phi_deg),
    1,
  )}°`;
  const pos = labelPosition(ctx, geom.contour, view, 12);
  drawChip(ctx, pos.x, pos.yTop, label, color, 12);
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
    ctx.strokeStyle = color;
    ctx.lineWidth = 2.1;
    ctx.stroke();
  } else {
    ctx.beginPath();
    points.forEach(([x, y], index) => {
      if (index === 0) ctx.moveTo(x, y);
      else ctx.lineTo(x, y);
    });
    ctx.strokeStyle = color;
    ctx.lineWidth = 2;
    ctx.stroke();
  }
  ctx.restore();

  // Rubber band while drawing the contour.
  if (!draft.closed && cursorScreen && points.length > 0) {
    const last = points[points.length - 1];
    ctx.save();
    ctx.strokeStyle = withAlpha(color, 0.8);
    ctx.lineWidth = 1.4;
    ctx.setLineDash([5, 4]);
    ctx.beginPath();
    ctx.moveTo(last[0], last[1]);
    ctx.lineTo(cursorScreen.x, cursorScreen.y);
    ctx.stroke();
    ctx.setLineDash([]);
    ctx.beginPath();
    ctx.arc(cursorScreen.x, cursorScreen.y, 3.6, 0, Math.PI * 2);
    ctx.fillStyle = withAlpha(color, 0.9);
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
    ctx.strokeStyle = '#0b0c0d';
    ctx.lineWidth = 1.3;
    ctx.stroke();
    if (hoverIndex === index && !endpoint) {
      ctx.beginPath();
      ctx.arc(sx, sy, radius + 4, 0, Math.PI * 2);
      ctx.strokeStyle = withAlpha(orange, 0.9);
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
      ctx.strokeStyle = orange;
      ctx.lineWidth = 4;
      ctx.lineJoin = 'round';
      ctx.lineCap = 'round';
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
    ctx.strokeStyle = withAlpha(orange, 0.72);
    ctx.lineWidth = 1.3;
    ctx.setLineDash([6, 5]);
    ctx.beginPath();
    ctx.moveTo(a[0], a[1]);
    ctx.lineTo(b[0], b[1]);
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
