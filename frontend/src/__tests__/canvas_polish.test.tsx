import { afterEach, describe, expect, it, vi } from 'vitest';
import type { Measurement, TemplateVariant } from '../api/types';
import { Canvas } from '../components/Canvas';
import { drawCandidate, drawMeasurement } from '../components/canvas/drawing';
import type { Candidate } from '../state';
import { render } from './test_utils';

class FakeImage {
  decoding = '';
  onload: (() => void) | null = null;
  onerror: (() => void) | null = null;
  naturalWidth = 100;
  naturalHeight = 80;
  width = 100;
  height = 80;
  private source = '';

  get src() {
    return this.source;
  }

  set src(value: string) {
    this.source = value;
    queueMicrotask(() => this.onload?.());
  }
}

function createRecordingContext() {
  const strokes: Array<{ strokeStyle: string; lineWidth: number }> = [];
  const fills: Array<{ fillStyle: string }> = [];
  const texts: Array<{ text: string; fillStyle: string }> = [];
  const state = { fillStyle: '', strokeStyle: '', lineWidth: 1 };
  const ctx: Record<string, unknown> = {
    canvas: { width: 800, height: 600 },
  };
  Object.defineProperties(ctx, {
    fillStyle: {
      get: () => state.fillStyle,
      set: (value: string) => {
        state.fillStyle = value;
      },
    },
    strokeStyle: {
      get: () => state.strokeStyle,
      set: (value: string) => {
        state.strokeStyle = value;
      },
    },
    lineWidth: {
      get: () => state.lineWidth,
      set: (value: number) => {
        state.lineWidth = value;
      },
    },
  });
  ctx.save = () => undefined;
  ctx.restore = () => undefined;
  ctx.beginPath = () => undefined;
  ctx.closePath = () => undefined;
  ctx.moveTo = () => undefined;
  ctx.lineTo = () => undefined;
  ctx.quadraticCurveTo = () => undefined;
  ctx.arc = () => undefined;
  ctx.setLineDash = () => undefined;
  ctx.fill = () => {
    fills.push({ fillStyle: state.fillStyle });
  };
  ctx.stroke = () => {
    strokes.push({ strokeStyle: state.strokeStyle, lineWidth: state.lineWidth });
  };
  ctx.fillText = (text: string) => {
    texts.push({ text, fillStyle: state.fillStyle });
  };
  ctx.measureText = (text: string) => ({ width: String(text).length * 7 });
  return {
    ctx: ctx as unknown as CanvasRenderingContext2D,
    strokes,
    fills,
    texts,
  };
}

const baseCanvasProps = {
  context: null,
  subject: '0001',
  series: 'high',
  frame: 'f1.jpg',
  selected: null,
  overlay: true,
  invert: false,
  crosshair: false,
  onionSkin: false,
  labelMode: 'full' as const,
  imageMode: 'enhanced' as const,
  candidate: null,
  templateDraft: null,
  activeRepeat: null,
  imageNonce: 0,
  contextLoading: false,
  contextError: null,
  onRetryContext: vi.fn(),
  onSelect: vi.fn(),
  onEdit: vi.fn(),
  onCandidateTransform: vi.fn(),
  onCandidateStage: vi.fn(),
  onZoomChange: vi.fn(),
  onDraftAddPoint: vi.fn(),
  onDraftCloseContour: vi.fn(),
  onDraftDragVertex: vi.fn(),
  onDraftInsertVertex: vi.fn(),
  onDraftDeleteVertex: vi.fn(),
  onDraftPickArcVertex: vi.fn(),
};

afterEach(() => {
  vi.unstubAllGlobals();
  vi.restoreAllMocks();
  document.body.innerHTML = '';
});

describe('Canvas visual polish states', () => {
  it('keeps mode badges compact while retaining full guidance in title and aria', () => {
    vi.stubGlobal('Image', FakeImage);
    vi.spyOn(HTMLCanvasElement.prototype, 'getContext').mockReturnValue(null);
    const first = render(
      <Canvas
        {...baseCanvasProps}
        templateDraft={{
          vertebra: 'L3',
          sourceImage: 'f1.jpg',
          contour: [
            [0, 0],
            [10, 0],
            [10, 10],
          ],
          closed: false,
          arcStart: null,
          arcEnd: null,
          arcLong: false,
          sign: 1,
          stage: 'contour',
          editingSource: null,
        }}
      />,
    );
    const draftBadge = document.querySelector('.mode-badge.is-draft');
    expect(draftBadge?.textContent).toContain('新建 L3 模板');
    expect(draftBadge?.getAttribute('title')).toContain('Esc 取消');
    expect(draftBadge?.getAttribute('aria-label')).toContain('点击添加顶点');
    first.unmount();

    const template: TemplateVariant = {
      version: 1,
      source_image: 'f1.jpg',
      angle_deg: 0,
      sign: 1,
      area_px2: 100,
      linear_size_px: 10,
      centroid: [5, 5],
      contour: [
        [0, 0],
        [10, 0],
        [10, 10],
        [0, 10],
      ],
    };
    const second = render(
      <Canvas
        {...baseCanvasProps}
        candidate={{
          vertebra: 'L3',
          template,
          transform: { cx: 5, cy: 5, lam: 1, phi_deg: 0 },
          sign: 1,
          stage: 'place',
          editing: false,
        }}
      />,
    );
    const placeBadge = document.querySelector('.mode-badge.is-place');
    expect(placeBadge?.textContent).toContain('放置 L3');
    expect(placeBadge?.getAttribute('title')).toBe('单击定位中心 · Esc 取消');
    second.unmount();
  });

  it('marks canvas busy and keeps loading/error overlay card structure', () => {
    vi.stubGlobal('Image', FakeImage);
    vi.spyOn(HTMLCanvasElement.prototype, 'getContext').mockReturnValue(null);
    const { unmount } = render(
      <Canvas {...baseCanvasProps} contextLoading />,
    );
    const canvas = document.querySelector<HTMLCanvasElement>('canvas.canvas');
    expect(canvas?.getAttribute('aria-label')).toBe('影像与标注画布');
    expect(canvas?.getAttribute('aria-busy')).toBe('true');
    expect(document.querySelector('.canvas-empty .empty-card.empty-card-compact')).not.toBeNull();
    expect(document.body.textContent).toContain('正在载入标注');
    unmount();
  });
});

describe('Canvas drawing contrast and labels', () => {
  const measurement: Measurement = {
    contour: [
      [10, 10],
      [40, 10],
      [40, 40],
      [10, 40],
    ],
    centroid: [25, 25],
    angle_deg: 10,
    sign: 1,
    area_px2: 900,
    review_state: 'confirmed',
    direction_status: 'measured',
  };
  const view = { scale: 1, tx: 0, ty: 0 };
  const project = (x: number, y: number): [number, number] => [x, y];

  it('adds a dark casing, readable label backing, and distinct hover/selected layers', () => {
    const normal = createRecordingContext();
    drawMeasurement(normal.ctx, measurement, 'L3', false, view, 'full', project);
    expect(normal.strokes).toContainEqual({
      strokeStyle: 'rgba(4, 6, 8, 0.55)',
      lineWidth: 3.3,
    });
    expect(normal.strokes).toContainEqual({ strokeStyle: '#30d158', lineWidth: 1.75 });
    expect(normal.fills).toContainEqual({ fillStyle: 'rgba(8, 10, 14, 0.88)' });
    expect(normal.texts.some((entry) => entry.text.includes('L3'))).toBe(true);

    const hovered = createRecordingContext();
    drawMeasurement(hovered.ctx, measurement, 'L3', false, view, 'full', project, true);
    expect(hovered.strokes).toContainEqual({
      strokeStyle: 'rgba(48, 209, 88, 0.26)',
      lineWidth: 6,
    });
    expect(hovered.strokes).toContainEqual({ strokeStyle: '#30d158', lineWidth: 2.05 });

    const selected = createRecordingContext();
    drawMeasurement(selected.ctx, measurement, 'L3', true, view, 'full', project);
    expect(selected.strokes).toContainEqual({
      strokeStyle: 'rgba(10, 132, 255, 0.42)',
      lineWidth: 7,
    });
    expect(selected.strokes).toContainEqual({ strokeStyle: '#ffd60a', lineWidth: 2.5 });
    expect(selected.fills).toContainEqual({ fillStyle: 'rgba(6, 8, 12, 0.94)' });
  });

  it('keeps candidate endplate, handles, and handle labels legible', () => {
    const template: TemplateVariant = {
      version: 1,
      source_image: 'f1.jpg',
      angle_deg: 0,
      sign: 1,
      area_px2: 10000,
      linear_size_px: 100,
      centroid: [50, 50],
      contour: [
        [0, 0],
        [100, 0],
        [100, 100],
        [0, 100],
      ],
      endplate: {
        angle_deg: 0,
        sign: 1,
        arc_points: [
          [0, 0],
          [50, -4],
          [100, 0],
        ],
      },
    };
    const candidate: Candidate = {
      vertebra: 'L3',
      template,
      transform: { cx: 100, cy: 100, lam: 1, phi_deg: 0 },
      sign: 1,
      stage: 'transform',
      editing: false,
    };
    const recording = createRecordingContext();
    drawCandidate(recording.ctx, candidate, view, project);
    expect(recording.strokes).toContainEqual({
      strokeStyle: 'rgba(4, 6, 8, 0.55)',
      lineWidth: 4.2,
    });
    expect(recording.strokes).toContainEqual({ strokeStyle: '#ff9f0a', lineWidth: 3.6 });
    expect(recording.strokes).toContainEqual({
      strokeStyle: 'rgba(4, 6, 8, 0.82)',
      lineWidth: 2,
    });
    expect(recording.fills).toContainEqual({ fillStyle: '#ff375f' });
    expect(recording.fills).toContainEqual({ fillStyle: '#bf5af2' });
    expect(recording.texts.some((entry) => entry.text === '旋转 R')).toBe(true);
    expect(recording.texts.some((entry) => entry.text === '缩放 S')).toBe(true);
  });
});
