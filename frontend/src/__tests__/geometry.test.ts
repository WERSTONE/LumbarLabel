import { describe, expect, it } from 'vitest';
import {
  arcIndices,
  arcPoints,
  boundingBox,
  buildTemplateDraftGeometry,
  directedAngleDeg,
  endplateEndpoints,
  fitLine,
  handlePositions,
  nearestEdgePoint,
  nearestVertexIndex,
  normalizeDeg,
  pointInPolygon,
  polygonArea,
  polygonCentroid,
  polygonSignedArea,
  similarityApply,
  transformPoint,
  transformTemplateGeometry,
  wrapDeg,
} from '../geometry';
import type { TemplateVariant } from '../api/types';

describe('wrapDeg', () => {
  it('wraps undirected angles into [-90, 90]', () => {
    expect(wrapDeg(0)).toBeCloseTo(0, 6);
    expect(wrapDeg(45)).toBeCloseTo(45, 6);
    expect(wrapDeg(90)).toBeCloseTo(90, 6);
    expect(wrapDeg(100)).toBeCloseTo(-80, 5);
    expect(wrapDeg(135)).toBeCloseTo(-45, 5);
    expect(wrapDeg(180)).toBeCloseTo(0, 5);
    expect(wrapDeg(-100)).toBeCloseTo(80, 5);
    expect(wrapDeg(370)).toBeCloseTo(10, 5);
  });

  it('normalizes rotation deltas into [-180, 180)', () => {
    expect(normalizeDeg(190)).toBeCloseTo(-170, 6);
    expect(normalizeDeg(-190)).toBeCloseTo(170, 6);
    expect(normalizeDeg(180)).toBeCloseTo(-180, 6);
    expect(normalizeDeg(540)).toBeCloseTo(-180, 6);
  });
});

describe('similarity transform', () => {
  it('matches p\' = dst + lam * R(phi) * (p - src)', () => {
    const src: [number, number] = [10, 20];
    const dst: [number, number] = [50, 60];
    expect(transformPoint([11, 20], src, dst, 1.5, 90)).toEqual([
      expect.closeTo(50, 6),
      expect.closeTo(61.5, 6),
    ]);
    expect(transformPoint([10, 21], src, dst, 2, 0)).toEqual([50, 62]);
    expect(transformPoint([10, 21], src, dst, 0.5, 180)).toEqual([50, 59.5]);
  });

  it('applies the same transform to a contour', () => {
    const contour: Array<[number, number]> = [
      [0, 0],
      [4, 0],
      [4, 2],
      [0, 2],
    ];
    const result = similarityApply(contour, [2, 1], [10, 10], 2, 90);
    // (0,0) - (2,1) = (-2,-1); R90 => (1,-2); *2 => (2,-4); + (10,10) => (12,6)
    expect(result[0][0]).toBeCloseTo(12, 6);
    expect(result[0][1]).toBeCloseTo(6, 6);
    expect(result[1][0]).toBeCloseTo(12, 6);
    expect(result[1][1]).toBeCloseTo(14, 6);
  });

  it('transformTemplateGeometry wraps angle, scales area and endplate', () => {
    const template: TemplateVariant = {
      version: 1,
      source_image: 'D:/data/0001/high_dose/D01.jpg',
      angle_deg: 15,
      sign: 1,
      area_px2: 100,
      linear_size_px: 10,
      centroid: [20, 30],
      contour: [
        [10, 20],
        [30, 20],
        [30, 40],
        [10, 40],
      ],
      endplate: {
        angle_deg: 15,
        sign: 1,
        arc_points: [
          [10, 20],
          [20, 20],
          [30, 20],
        ],
      },
    };
    const geometry = transformTemplateGeometry(template, {
      cx: 100,
      cy: 200,
      lam: 2,
      phi_deg: 30,
    });
    expect(geometry.angle_deg).toBeCloseTo(45, 6);
    expect(geometry.directed_angle_deg).toBeCloseTo(45, 6);
    expect(geometry.area_px2).toBeCloseTo(400, 6);
    expect(geometry.centroid).toEqual([100, 200]);
    const c = Math.cos(Math.PI / 6);
    const s = Math.sin(Math.PI / 6);
    const endpoints = endplateEndpoints(geometry.endplate_points);
    expect(endpoints).not.toBeNull();
    // Arc endpoints (10,20) and (30,20) are (-10,-10) and (10,-10) from centroid (20,30).
    expect(endpoints?.[0][0]).toBeCloseTo(100 + 2 * (c * -10 - s * -10), 6);
    expect(endpoints?.[0][1]).toBeCloseTo(200 + 2 * (s * -10 + c * -10), 6);
    expect(endpoints?.[1][0]).toBeCloseTo(100 + 2 * (c * 10 - s * -10), 6);
    expect(endpoints?.[1][1]).toBeCloseTo(200 + 2 * (s * 10 + c * -10), 6);

    const flipped = transformTemplateGeometry(template, {
      cx: 0,
      cy: 0,
      lam: 1,
      phi_deg: 0,
      });
    expect(flipped.angle_deg).toBeCloseTo(15, 6);
    expect(directedAngleDeg(flipped.angle_deg, -1)).toBeCloseTo(195, 6);
  });

  it('handle positions follow R(phi) * [0, -1.6r] and [1.6r, 0]', () => {
    const contour: Array<[number, number]> = [
      [-2, 0],
      [0, -2],
      [2, 0],
      [0, 2],
    ];
    const handles = handlePositions(contour, [0, 0], 90);
    expect(handles.radius).toBeCloseTo(2, 6);
    expect(handles.rotate[0]).toBeCloseTo(3.2, 6);
    expect(handles.rotate[1]).toBeCloseTo(0, 6);
    expect(handles.scale[0]).toBeCloseTo(0, 6);
    expect(handles.scale[1]).toBeCloseTo(3.2, 6);
  });
});

describe('polygon primitives', () => {
  it('computes signed and absolute area', () => {
    const square: Array<[number, number]> = [
      [0, 0],
      [10, 0],
      [10, 10],
      [0, 10],
    ];
    expect(polygonSignedArea(square)).toBeCloseTo(100, 6);
    expect(polygonArea([...square].reverse())).toBeCloseTo(100, 6);
    expect(polygonArea([[0, 0], [5, 0]])).toBe(0);
  });

  it('computes area-weighted centroid and falls back for degenerate input', () => {
    const triangle: Array<[number, number]> = [
      [0, 0],
      [6, 0],
      [0, 3],
    ];
    expect(polygonCentroid(triangle)).toEqual([2, 1]);
    expect(polygonCentroid([[2, 4], [4, 6]])).toEqual([3, 5]);
    expect(polygonCentroid([[1, 1], [1, 1], [1, 1]])).toEqual([1, 1]);
  });

  it('computes bounding boxes and point-in-polygon', () => {
    const box = boundingBox([
      [10, 5],
      [-2, 20],
      [4, -3],
    ]);
    expect(box).toEqual({
      minX: -2,
      minY: -3,
      maxX: 10,
      maxY: 20,
      width: 12,
      height: 23,
    });
    const square: Array<[number, number]> = [
      [0, 0],
      [10, 0],
      [10, 10],
      [0, 10],
    ];
    expect(pointInPolygon([5, 5], square)).toBe(true);
    expect(pointInPolygon([15, 5], square)).toBe(false);
    expect(pointInPolygon([-1, -1], square)).toBe(false);
  });

  it('returns null endplate endpoints for an empty arc', () => {
    expect(endplateEndpoints([])).toBeNull();
    expect(endplateEndpoints([[1, 2], [3, 4]])).toEqual([[1, 2], [3, 4]]);
  });
});

describe('arc and template draft helpers', () => {
  const square: Array<[number, number]> = [
    [0, 0],
    [10, 0],
    [10, 10],
    [0, 10],
  ];

  it('resolves short and long contour arcs with ordered indices', () => {
    expect(arcIndices(square, 0, 2, false)).toEqual([0, 1, 2]);
    expect(arcIndices(square, 0, 2, true)).toEqual([0, 3, 2]);
    expect(arcIndices(square, 3, 1, false)).toEqual([3, 0, 1]);
    expect(arcIndices(square, 3, 1, true)).toEqual([3, 2, 1]);
    const arc = arcPoints(square, [0, 1, 2]);
    expect(arc).toHaveLength(3);
  });

  it('fits a total-least-squares line and wraps the angle', () => {
    const horizontal = fitLine([
      [0, 0],
      [10, 0],
      [20, 0],
    ]);
    expect(horizontal).not.toBeNull();
    expect(horizontal?.center).toEqual([10, 0]);
    expect(horizontal?.angleDeg).toBeCloseTo(0, 6);
    expect(horizontal?.span).toBeCloseTo(20, 6);
    expect(horizontal?.rms).toBeCloseTo(0, 6);

    const vertical = fitLine([
      [5, 0],
      [5, 10],
      [5, 20],
    ]);
    expect(vertical?.angleDeg).toBeCloseTo(90, 6);

    const diagonal = fitLine([
      [0, 0],
      [10, 10],
      [20, 20],
    ]);
    expect(Math.abs(diagonal?.angleDeg ?? 0)).toBeCloseTo(45, 5);
  });

  it('builds draft geometry with centroid, area, arc and directed angle', () => {
    const geometry = buildTemplateDraftGeometry({
      contour: square,
      closed: true,
      arcStart: 0,
      arcEnd: 1,
      arcLong: false,
      sign: -1,
    });
    expect(geometry.area_px2).toBeCloseTo(100, 6);
    expect(geometry.centroid).toEqual([5, 5]);
    expect(geometry.arc?.indices).toEqual([0, 1]);
    expect(geometry.angle_deg).toBeCloseTo(0, 6);
    expect(geometry.directed_angle_deg).toBeCloseTo(180, 6);
    const longArc = buildTemplateDraftGeometry({
      contour: square,
      closed: true,
      arcStart: 0,
      arcEnd: 1,
      arcLong: true,
      sign: 1,
    });
    expect(longArc.arc?.indices).toEqual([0, 3, 2, 1]);
  });

  it('returns null arc when endpoints are incomplete', () => {
    const geometry = buildTemplateDraftGeometry({
      contour: square,
      closed: true,
      arcStart: 0,
      arcEnd: null,
      sign: 1,
    });
    expect(geometry.arc).toBeNull();
    expect(geometry.angle_deg).toBeNull();
  });

  it('finds nearest edge projections for Alt+click insertion', () => {
    const edge = nearestEdgePoint(square, [4, -2], true);
    expect(edge?.index).toBe(0);
    expect(edge?.point[0]).toBeCloseTo(4, 6);
    expect(edge?.point[1]).toBeCloseTo(0, 6);
    expect(edge?.distance).toBeCloseTo(2, 6);
    expect(nearestVertexIndex(square, [0.5, 0.5])?.index).toBe(0);
  });
});
