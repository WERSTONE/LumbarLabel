import type { Measurement, Point, TemplateVariant } from '../../api/types';
import type { AgentGhost } from '../../lib/agentProcess';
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

function drawChip(
  ctx: CanvasRenderingContext2D,
  x: number,
  yTop: number,
  text: string,
  color: string,
  fontSize: number,
  chip = true,
  emphasis = false,
): void {
  ctx.save();
  ctx.font = `600 ${fontSize}px ${FONT_STACK}`;
  ctx.textBaseline = 'middle';
  const padX = chip ? 5 : 4;
  const height = fontSize + (chip ? 8 : 7);
  const width = ctx.measureText(text).width + padX * 2;
  if (chip) {
    roundRectPath(ctx, x, yTop, width, height, 4);
    ctx.fillStyle = emphasis ? LABEL_BG_EMPHASIS : LABEL_BG;
    ctx.fill();
    ctx.strokeStyle = withAlpha(color, emphasis ? 0.72 : 0.46);
    ctx.lineWidth = 1;
    ctx.stroke();
  } else {
    ctx.fillStyle = 'rgba(0, 0, 0, 0.78)';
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
  drawChip(ctx, pos.x, pos.yTop, label, color, fontSize, true, selected);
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
}

const C_GHOST_CANDIDATE = '#bf5af2';
const C_GHOST_DRAFT = '#ffd60a';
const C_GHOST_MISSING = '#ff9f0a';
const C_GHOST_CONFLICT = '#ff453a';

function ghostAngleText(angle: number): string {
  const rounded = Number(angle.toFixed(1));
  return `${Object.is(rounded, -0) ? 0 : rounded}°`;
}

function truncateGhostText(value: string, max: number): string {
  return value.length > max ? `${value.slice(0, Math.max(1, max - 1))}…` : value;
}

function ghostActionVerb(action: string | null | undefined): string {
  if (action === 'fit') return '拟合';
  if (action === 'transform') return '调整';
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
  view: Viewport,
  project: (x: number, y: number) => [number, number],
  options: AgentGhostDrawOptions = {},
): void {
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
    const reason = ghost.reason
      ? ` · ${truncateGhostText(ghost.reason, 28)}`
      : '';
    drawChip(
      ctx,
      x + radius + 6,
      y - 12,
      `AI 缺失 · ${ghost.vertebra}${reason}`,
      C_GHOST_MISSING,
      11,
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

    const pos = labelPosition(ctx, geom.contour, view, 12);
    let label: string;
    if (ghost.state === 'draft') {
      label = `AI 草稿 · ${ghost.vertebra}`;
    } else if (ghost.state === 'conflict') {
      const reason = ghost.reason
        ? `：${truncateGhostText(ghost.reason, 24)}`
        : '';
      label = `AI 冲突 · ${ghost.vertebra}${reason}`;
    } else {
      const angle = transform?.angle_deg ?? transform?.phi_deg ?? 0;
      const lam = transform?.lam ?? 1;
      const parts = [
        `AI ${ghost.vertebra}`,
        `×${lam.toFixed(2)}`,
        ghostAngleText(angle),
        `· ${ghostActionVerb(ghost.action)}`,
      ];
      if (typeof ghost.score === 'number' && Number.isFinite(ghost.score)) {
        parts.push(`score ${ghost.score.toFixed(2)}`);
      }
      label = parts.join(' ');
    }
    drawChip(ctx, pos.x, pos.yTop, label, color, 12, true, ghost.state === 'candidate');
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
    const reason = ghost.reason
      ? `：${truncateGhostText(ghost.reason, 24)}`
      : '';
    fallbackLabel = `AI 冲突 · ${ghost.vertebra}${reason}`;
  } else {
    const angle = transform?.angle_deg ?? transform?.phi_deg ?? 0;
    const lam = transform?.lam ?? 1;
    fallbackLabel = `AI ${ghost.vertebra} ×${lam.toFixed(2)} ${ghostAngleText(angle)} · ${ghostActionVerb(ghost.action)}`;
  }
  drawChip(ctx, px + 10, py - 24, fallbackLabel, color, 11.5);
}
