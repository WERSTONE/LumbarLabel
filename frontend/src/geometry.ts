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
