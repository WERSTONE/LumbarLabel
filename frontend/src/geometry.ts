import type { Point, TemplateVariant, Transform } from './api/types';

const DEG = Math.PI / 180;
const RAD = 180 / Math.PI;

/**
 * Wrap an undirected line angle into [-90, 90] degrees.
 * Mirrors geometry.wrap_deg in the Python core.
 */
export function wrapDeg(angleDeg: number): number {
  const a = Number(angleDeg) * DEG;
  const wrapped = 0.5 * Math.atan2(Math.sin(2 * a), Math.cos(2 * a)) * RAD;
  return Object.is(wrapped, -0) ? 0 : wrapped;
}

/** Normalize an angle (e.g. a rotation delta) into [-180, 180). */
export function normalizeDeg(angleDeg: number): number {
  const value = ((((Number(angleDeg) + 180) % 360) + 360) % 360) - 180;
  return Object.is(value, -0) ? 0 : value;
}

export function clamp(value: number, low: number, high: number): number {
  return Math.min(high, Math.max(low, value));
}

/** p' = dstCenter + lam * R(phi) * (p - srcCenter). */
export function transformPoint(
  point: Point,
  srcCenter: Point,
  dstCenter: Point,
  lam: number,
  phiDeg: number,
): Point {
  const phi = phiDeg * DEG;
  const c = Math.cos(phi);
  const s = Math.sin(phi);
  const dx = point[0] - srcCenter[0];
  const dy = point[1] - srcCenter[1];
  return [
    dstCenter[0] + lam * (c * dx - s * dy),
    dstCenter[1] + lam * (s * dx + c * dy),
  ];
}

/** Matches geometry.similarity_apply: p' = dst + lam * R(phi) * (p - src). */
export function similarityApply(
  points: readonly Point[],
  srcCenter: Point,
  dstCenter: Point,
  lam: number,
  phiDeg: number,
): Point[] {
  const phi = phiDeg * DEG;
  const c = Math.cos(phi);
  const s = Math.sin(phi);
  const l = Number(lam);
  const sx = srcCenter[0];
  const sy = srcCenter[1];
  const dx = dstCenter[0];
  const dy = dstCenter[1];
  return points.map(([px, py]) => {
    const x = px - sx;
    const y = py - sy;
    return [dx + l * (c * x - s * y), dy + l * (s * x + c * y)];
  });
}

export function polygonSignedArea(points: readonly Point[]): number {
  if (points.length < 3) return 0;
  let sum = 0;
  for (let i = 0; i < points.length; i += 1) {
    const [x1, y1] = points[i];
    const [x2, y2] = points[(i + 1) % points.length];
    sum += x1 * y2 - x2 * y1;
  }
  return 0.5 * sum;
}

export function polygonArea(points: readonly Point[]): number {
  return Math.abs(polygonSignedArea(points));
}

export function polygonCentroid(points: readonly Point[]): Point {
  if (points.length === 0) {
    throw new Error('empty polygon');
  }
  if (points.length < 3) {
    let sx = 0;
    let sy = 0;
    for (const [x, y] of points) {
      sx += x;
      sy += y;
    }
    return [sx / points.length, sy / points.length];
  }
  let crossSum = 0;
  let cx = 0;
  let cy = 0;
  for (let i = 0; i < points.length; i += 1) {
    const [x1, y1] = points[i];
    const [x2, y2] = points[(i + 1) % points.length];
    const cross = x1 * y2 - x2 * y1;
    crossSum += cross;
    cx += (x1 + x2) * cross;
    cy += (y1 + y2) * cross;
  }
  const signed = 0.5 * crossSum;
  if (Math.abs(signed) < 1e-12) {
    let sx = 0;
    let sy = 0;
    for (const [x, y] of points) {
      sx += x;
      sy += y;
    }
    return [sx / points.length, sy / points.length];
  }
  return [cx / (6 * signed), cy / (6 * signed)];
}

export interface BoundingBox {
  minX: number;
  minY: number;
  maxX: number;
  maxY: number;
  width: number;
  height: number;
}

export function boundingBox(points: readonly Point[]): BoundingBox {
  if (points.length === 0) {
    return { minX: 0, minY: 0, maxX: 0, maxY: 0, width: 0, height: 0 };
  }
  let minX = Infinity;
  let minY = Infinity;
  let maxX = -Infinity;
  let maxY = -Infinity;
  for (const [x, y] of points) {
    if (x < minX) minX = x;
    if (y < minY) minY = y;
    if (x > maxX) maxX = x;
    if (y > maxY) maxY = y;
  }
  return { minX, minY, maxX, maxY, width: maxX - minX, height: maxY - minY };
}

export function radiusFromCentroid(points: readonly Point[], centroid: Point): number {
  if (points.length === 0) return 1;
  let max = 0;
  for (const [x, y] of points) {
    const d = Math.hypot(x - centroid[0], y - centroid[1]);
    if (d > max) max = d;
  }
  return max;
}

export function pointInPolygon(point: Point, points: readonly Point[]): boolean {
  const [x, y] = point;
  let inside = false;
  for (let i = 0, j = points.length - 1; i < points.length; j = i, i += 1) {
    const [xi, yi] = points[i];
    const [xj, yj] = points[j];
    if (yi > y !== yj > y) {
      const xin = xi + ((y - yi) * (xj - xi)) / (yj - yi);
      if (xin > x) inside = !inside;
    }
  }
  return inside;
}

/** Matches geometry.directed_angle_deg: sign < 0 flips the arrow by 180°. */
export function directedAngleDeg(angleDeg: number, sign: number): number {
  return Number(angleDeg) + (sign < 0 ? 180 : 0);
}

export function directionUnit(angleDeg: number, sign = 1): Point {
  const theta = directedAngleDeg(angleDeg, sign) * DEG;
  return [Math.cos(theta), Math.sin(theta)];
}

export interface HandlePositions {
  rotate: Point;
  scale: Point;
  radius: number;
}

/**
 * Handle positions in image coordinates. Same formula as
 * canvas.handle_positions (lib) / controller._drag_transform.
 */
export function handlePositions(
  contour: readonly Point[],
  centroid: Point,
  phiDeg: number,
): HandlePositions {
  const radius = Math.max(radiusFromCentroid(contour, centroid), 1);
  const phi = phiDeg * DEG;
  const c = Math.cos(phi);
  const s = Math.sin(phi);
  // R(phi) @ [0, -1.6r] and R(phi) @ [1.6r, 0]
  return {
    rotate: [centroid[0] + 1.6 * radius * s, centroid[1] - 1.6 * radius * c],
    scale: [centroid[0] + 1.6 * radius * c, centroid[1] + 1.6 * radius * s],
    radius,
  };
}

export function endplateEndpoints(arcPoints: readonly Point[]): [Point, Point] | null {
  if (arcPoints.length === 0) return null;
  return [arcPoints[0], arcPoints[arcPoints.length - 1]];
}

export interface CandidateGeometry {
  contour: Point[];
  centroid: Point;
  endplate_points: Point[];
  endplate_endpoints: [Point, Point] | null;
  angle_deg: number;
  directed_angle_deg: number;
  sign: number;
  area_px2: number;
  lam: number;
  phi_deg: number;
}

/**
 * Build the display geometry of a template placed with a similarity transform.
 * angle_deg wraps(template.angle_deg + phi_deg); area scales by lam^2.
 */
export function transformTemplateGeometry(
  template: Pick<TemplateVariant, 'contour' | 'centroid' | 'angle_deg' | 'sign' | 'area_px2' | 'endplate'>,
  transform: Transform,
): CandidateGeometry {
  const dst: Point = [transform.cx, transform.cy];
  const lam = Number(transform.lam);
  const phi = Number(transform.phi_deg);
  const contour = similarityApply(template.contour, template.centroid, dst, lam, phi);
  const endplatePoints = similarityApply(
    template.endplate?.arc_points ?? [],
    template.centroid,
    dst,
    lam,
    phi,
  );
  const angle = wrapDeg(Number(template.angle_deg) + phi);
  const sign = Number(template.sign ?? template.endplate?.sign ?? 1);
  return {
    contour,
    centroid: [transform.cx, transform.cy],
    endplate_points: endplatePoints,
    endplate_endpoints: endplateEndpoints(endplatePoints),
    angle_deg: angle,
    directed_angle_deg: directedAngleDeg(angle, sign),
    sign,
    area_px2: Number(template.area_px2) * lam * lam,
    lam,
    phi_deg: phi,
  };
}

/** Transform endplate arc points for a candidate template. */
export function transformEndplate(
  template: Pick<TemplateVariant, 'centroid' | 'endplate'>,
  transform: Transform,
): Point[] {
  return similarityApply(
    template.endplate?.arc_points ?? [],
    template.centroid,
    [transform.cx, transform.cy],
    transform.lam,
    transform.phi_deg,
  );
}

export function fmtSigned(value: number, digits = 1): string {
  const rounded = Number(value.toFixed(digits));
  const sign = rounded > 0 ? '+' : '';
  return `${sign}${rounded.toFixed(digits)}`;
}

export function fmtLambda(value: number): string {
  return `×${Number(value).toFixed(3)}`;
}

// ---------------------------------------------------------------------------
// Template authoring helpers
// ---------------------------------------------------------------------------

/** Ordered contour indices from a to b along the polygon boundary. */
export function arcIndices(
  points: readonly Point[],
  a: number,
  b: number,
  long = false,
): number[] {
  const n = points.length;
  if (n < 2) return [];
  const start = ((Math.trunc(a) % n) + n) % n;
  const end = ((Math.trunc(b) % n) + n) % n;
  const forwardCount = ((end - start) % n + n) % n;
  const backwardCount = ((start - end) % n + n) % n;
  const forward: number[] = [];
  for (let k = 0; k <= forwardCount; k += 1) forward.push((start + k) % n);
  const backward: number[] = [];
  for (let k = 0; k <= backwardCount; k += 1) backward.push(((start - k) % n + n) % n);
  const lengthOf = (indices: number[]): number => {
    let total = 0;
    for (let i = 1; i < indices.length; i += 1) {
      const p = points[indices[i - 1]];
      const q = points[indices[i]];
      total += Math.hypot(q[0] - p[0], q[1] - p[1]);
    }
    return total;
  };
  const shorter = lengthOf(forward) <= lengthOf(backward) ? forward : backward;
  const chosen = long ? (shorter === forward ? backward : forward) : shorter;
  return chosen;
}

export function arcPoints(points: readonly Point[], indices: readonly number[]): Point[] {
  return indices.map((index) => points[index]).filter((point): point is Point => Boolean(point));
}

export interface LineFitResult {
  center: Point;
  angleDeg: number;
  rms: number;
  span: number;
}

/** Total-least-squares (PCA) line fit. Mirrors geometry.fit_line for endplate previews. */
export function fitLine(points: readonly Point[]): LineFitResult | null {
  if (points.length < 2) return null;
  let cx = 0;
  let cy = 0;
  for (const [x, y] of points) {
    cx += x;
    cy += y;
  }
  cx /= points.length;
  cy /= points.length;
  let sxx = 0;
  let sxy = 0;
  let syy = 0;
  let distinct = false;
  for (const [x, y] of points) {
    const dx = x - cx;
    const dy = y - cy;
    sxx += dx * dx;
    sxy += dx * dy;
    syy += dy * dy;
    if (Math.hypot(dx, dy) > 1e-9) distinct = true;
  }
  if (!distinct || sxx + syy < 1e-12) return null;
  const theta = 0.5 * Math.atan2(2 * sxy, sxx - syy);
  const ux = Math.cos(theta);
  const uy = Math.sin(theta);
  const nx = -uy;
  const ny = ux;
  let minProj = Infinity;
  let maxProj = -Infinity;
  let residSum = 0;
  for (const [x, y] of points) {
    const dx = x - cx;
    const dy = y - cy;
    const proj = dx * ux + dy * uy;
    if (proj < minProj) minProj = proj;
    if (proj > maxProj) maxProj = proj;
    const resid = dx * nx + dy * ny;
    residSum += resid * resid;
  }
  return {
    center: [cx, cy],
    angleDeg: wrapDeg(theta * RAD),
    rms: Math.sqrt(residSum / points.length),
    span: maxProj - minProj,
  };
}

export interface DraftGeometryInput {
  contour: readonly Point[];
  closed?: boolean;
  arcStart: number | null;
  arcEnd: number | null;
  arcLong?: boolean;
  sign?: number;
}

export interface DraftArcGeometry {
  indices: number[];
  points: Point[];
  angle_deg: number;
  rms_px: number;
  span_px: number;
  center: Point;
}

export interface TemplateDraftGeometry {
  area_px2: number;
  centroid: Point | null;
  arc: DraftArcGeometry | null;
  angle_deg: number | null;
  directed_angle_deg: number | null;
  sign: number;
}

export function buildTemplateDraftGeometry(
  draft: DraftGeometryInput,
): TemplateDraftGeometry {
  const contour = draft.contour.map((point): Point => [point[0], point[1]]);
  const hasPolygon = contour.length >= 3;
  const area = hasPolygon ? polygonArea(contour) : 0;
  let centroid: Point | null = null;
  if (contour.length > 0) {
    if (hasPolygon) {
      centroid = polygonCentroid(contour);
    } else {
      let sx = 0;
      let sy = 0;
      for (const [x, y] of contour) {
        sx += x;
        sy += y;
      }
      centroid = [sx / contour.length, sy / contour.length];
    }
  }
  let arc: DraftArcGeometry | null = null;
  if (
    draft.closed &&
    draft.arcStart !== null &&
    draft.arcEnd !== null &&
    draft.arcStart !== draft.arcEnd &&
    contour.length >= 2
  ) {
    const indices = arcIndices(contour, draft.arcStart, draft.arcEnd, Boolean(draft.arcLong));
    const points = arcPoints(contour, indices);
    const fit = fitLine(points);
    if (fit) {
      arc = {
        indices,
        points,
        angle_deg: fit.angleDeg,
        rms_px: fit.rms,
        span_px: fit.span,
        center: fit.center,
      };
    }
  }
  const sign = Number(draft.sign ?? 1) < 0 ? -1 : 1;
  return {
    area_px2: area,
    centroid,
    arc,
    angle_deg: arc ? arc.angle_deg : null,
    directed_angle_deg: arc ? directedAngleDeg(arc.angle_deg, sign) : null,
    sign,
  };
}

export function nearestVertexIndex(
  points: readonly Point[],
  point: Point,
): { index: number; distance: number } | null {
  if (points.length === 0) return null;
  let best = 0;
  let bestDist = Infinity;
  for (let i = 0; i < points.length; i += 1) {
    const dist = Math.hypot(points[i][0] - point[0], points[i][1] - point[1]);
    if (dist < bestDist) {
      bestDist = dist;
      best = i;
    }
  }
  return { index: best, distance: bestDist };
}

export interface NearestEdgeResult {
  /** Edge starting vertex index (edge runs from index to (index + 1) % n). */
  index: number;
  point: Point;
  distance: number;
}

export function nearestEdgePoint(
  points: readonly Point[],
  point: Point,
  closed = true,
): NearestEdgeResult | null {
  const n = points.length;
  if (n < 2) return null;
  const edgeCount = closed ? n : n - 1;
  let best: NearestEdgeResult | null = null;
  for (let i = 0; i < edgeCount; i += 1) {
    const a = points[i];
    const b = points[(i + 1) % n];
    const vx = b[0] - a[0];
    const vy = b[1] - a[1];
    const lenSq = vx * vx + vy * vy;
    let t = lenSq > 1e-12 ? ((point[0] - a[0]) * vx + (point[1] - a[1]) * vy) / lenSq : 0;
    t = clamp(t, 0, 1);
    const projected: Point = [a[0] + vx * t, a[1] + vy * t];
    const distance = Math.hypot(point[0] - projected[0], point[1] - projected[1]);
    if (!best || distance < best.distance) {
      best = { index: i, point: projected, distance };
    }
  }
  return best;
}
