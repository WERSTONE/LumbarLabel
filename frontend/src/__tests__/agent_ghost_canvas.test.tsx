import { afterEach, describe, expect, it, vi } from 'vitest';
import type { AgentGhost } from '../lib/agentProcess';
import type { Measurement, TemplateVariant } from '../api/types';
import { Canvas } from '../components/Canvas';
import { drawAgentGhost } from '../components/canvas/drawing';
import { render } from './test_utils';

function createRecordingContext(canvasSize = { width: 800, height: 600 }) {
  const texts: string[] = [];
  const textCalls: Array<{ text: string; x: number; y: number }> = [];
  const strokes: Array<{ strokeStyle: string; lineWidth: number }> = [];
  const state = { fillStyle: '', strokeStyle: '', lineWidth: 1 };
  const ctx: Record<string, unknown> = {
    canvas: canvasSize,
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
  ctx.fill = () => undefined;
  ctx.stroke = () => {
    strokes.push({ strokeStyle: state.strokeStyle, lineWidth: state.lineWidth });
  };
  ctx.fillText = (text: string, x: number, y: number) => {
    texts.push(text);
    textCalls.push({ text, x, y });
  };
  ctx.measureText = (text: string) => ({ width: String(text).length * 7 });
  return {
    ctx: ctx as unknown as CanvasRenderingContext2D,
    texts,
    textCalls,
    strokes,
  };
}

const template: TemplateVariant = {
  version: 1,
  source_image: 'tpl.jpg',
  angle_deg: 0,
  sign: 1,
  area_px2: 1000,
  linear_size_px: 30,
  centroid: [0, 0],
  contour: [
    [-10, -10],
    [10, -10],
    [10, 10],
    [-10, 10],
  ],
  endplate: {
    angle_deg: 0,
    sign: 1,
    arc_points: [
      [-10, -10],
      [0, -12],
      [10, -10],
    ],
  },
};

const view = { scale: 1, tx: 0, ty: 0 };
const project = (x: number, y: number): [number, number] => [x, y];

function makeGhost(overrides: Partial<AgentGhost> = {}): AgentGhost {
  return {
    frame: 'f1.jpg',
    series: 'high',
    vertebra: 'L3',
    state: 'candidate',
    transform: { cx: 300, cy: 552, lam: 0.31, phi_deg: 12 },
    seq: 1,
    action: 'fit',
    ...overrides,
  };
}

afterEach(() => {
  vi.unstubAllGlobals();
  vi.restoreAllMocks();
  document.body.innerHTML = '';
});

describe('drawAgentGhost', () => {
  it('draws candidate contour, endplate, compact label and movement trail', () => {
    const { ctx, texts } = createRecordingContext();
    drawAgentGhost(ctx, makeGhost({ score: 0.42 }), template, view, project, {
      anchor: null,
    });
    const label = texts.join(' ');
    expect(label).toContain('AI L3');
    expect(label).toContain('×0.31');
    expect(label).toContain('12°');
    expect(label).toContain('拟合');
    expect(label).not.toContain('score 0.42');
  });

  it('labels locate ghost candidates with the locate verb', () => {
    const { ctx, texts } = createRecordingContext();
    drawAgentGhost(
      ctx,
      makeGhost({ action: 'locate', score: 0.35 }),
      template,
      view,
      project,
      { anchor: null },
    );
    const label = texts.join(' ');
    expect(label).toContain('AI L3');
    expect(label).toContain('×0.31');
    expect(label).toContain('12°');
    expect(label).toContain('定位');
    expect(label).not.toContain('score');
  });

  it('draws before-transform path when the candidate moved', () => {
    const { ctx, texts } = createRecordingContext();
    drawAgentGhost(
      ctx,
      makeGhost({
        action: 'transform',
        beforeTransform: { cx: 280, cy: 552, lam: 0.3, phi_deg: 12 },
      }),
      template,
      view,
      project,
    );
    expect(texts.join(' ')).toContain('调整');
  });

  it('draws draft, missing and conflict labels with fallback when no template', () => {
    const draft = createRecordingContext();
    drawAgentGhost(
      draft.ctx,
      makeGhost({ state: 'draft', label: 'AI 草稿', action: 'save_draft' }),
      null,
      view,
      project,
    );
    expect(draft.texts.join(' ')).toContain('AI 草稿 · L3');

    const missing = createRecordingContext();
    drawAgentGhost(
      missing.ctx,
      makeGhost({
        state: 'missing',
        transform: undefined,
        reason: 'endplate_not_visible',
      }),
      null,
      view,
      project,
      { anchor: [320, 560] },
    );
    expect(missing.texts.join(' ')).toContain('AI 缺失 · L3');
    expect(missing.texts.join(' ')).toContain('终板不可见');

    const conflict = createRecordingContext();
    drawAgentGhost(
      conflict.ctx,
      makeGhost({
        state: 'conflict',
        reason: 'manual draft exists',
        label: '冲突：人工草稿',
      }),
      template,
      view,
      project,
    );
    expect(conflict.texts.join(' ')).toContain('AI 冲突 · L3');
    expect(conflict.texts.join(' ')).toContain('人工草稿');

    const anchorOnly = createRecordingContext();
    drawAgentGhost(
      anchorOnly.ctx,
      makeGhost({ state: 'missing', transform: undefined }),
      null,
      view,
      project,
      { anchor: [10, 10] },
    );
    expect(anchorOnly.texts.join(' ')).toContain('AI 缺失 · L3');
  });

  it('clamps and truncates ghost chips inside narrow canvas bounds', () => {
    const width = 150;
    const height = 110;
    const { ctx, textCalls } = createRecordingContext({ width, height });
    drawAgentGhost(
      ctx,
      makeGhost({
        vertebra: 'L3',
        state: 'conflict',
        transform: { cx: 142, cy: 96, lam: 0.31, phi_deg: 12 },
        beforeTransform: null,
        reason: 'a_very_long_conflict_reason_for_narrow_canvas',
      }),
      template,
      view,
      project,
      { bounds: { width, height } },
    );
    const label = textCalls[textCalls.length - 1];
    expect(label).toBeDefined();
    expect(label.x).toBeGreaterThanOrEqual(3);
    expect(label.y).toBeGreaterThan(0);
    expect(label.y).toBeLessThan(height);
    const textWidth = Array.from(label.text).length * 7;
    const chipLeft = label.x - 5;
    expect(chipLeft).toBeGreaterThanOrEqual(2.5);
    expect(chipLeft + textWidth + 10).toBeLessThanOrEqual(width - 2.5);
    expect(label.text).toContain('…');
  });

  it('moves duplicate ghost labels away from occupied manual labels', () => {
    const first = createRecordingContext();
    const occupied: Array<{ x: number; y: number; width: number; height: number }> = [];
    drawAgentGhost(
      first.ctx,
      makeGhost({ vertebra: 'L3' }),
      template,
      view,
      project,
      { bounds: { width: 800, height: 600 }, occupied },
    );
    const second = createRecordingContext();
    drawAgentGhost(
      second.ctx,
      makeGhost({ vertebra: 'L4' }),
      template,
      view,
      project,
      { bounds: { width: 800, height: 600 }, occupied },
    );
    const firstLabel = first.textCalls.find((call) => call.text.includes('AI L3'));
    const secondLabel = second.textCalls.find((call) => call.text.includes('AI L4'));
    expect(firstLabel).toBeDefined();
    expect(secondLabel).toBeDefined();
    expect(
      firstLabel!.x !== secondLabel!.x || firstLabel!.y !== secondLabel!.y,
    ).toBe(true);
    expect(occupied).toHaveLength(2);
  });
});

describe('Canvas agent ghost layer', () => {
  it('renders with ghosts without intercepting pointer handlers', () => {
    vi.spyOn(HTMLCanvasElement.prototype, 'getContext').mockReturnValue(null);
    const onSelect = vi.fn();
    const measurement: Measurement = {
      contour: [
        [0, 0],
        [10, 0],
        [10, 10],
        [0, 10],
      ],
      centroid: [5, 5],
      angle_deg: 0,
      sign: 1,
      area_px2: 100,
      review_state: 'confirmed',
    };
    const { unmount } = render(
      <Canvas
        context={{
          subject: '0001',
          series: 'high',
          frame: 'f1.jpg',
          frame_index: 0,
          frame_count: 1,
          templates: { L3: [template] },
          frame_detail: { vertebrae: { L3: measurement }, missing: {} },
        }}
        subject="0001"
        series="high"
        frame="f1.jpg"
        selected={null}
        overlay
        invert={false}
        crosshair={false}
        onionSkin={false}
        labelMode="full"
        imageMode="enhanced"
        candidate={null}
        templateDraft={null}
        agentGhosts={[makeGhost()]}
        activeRepeat={null}
        imageNonce={0}
        contextLoading={false}
        contextError={null}
        onRetryContext={vi.fn()}
        onSelect={onSelect}
        onEdit={vi.fn()}
        onCandidateTransform={vi.fn()}
        onCandidateStage={vi.fn()}
        onZoomChange={vi.fn()}
        onDraftAddPoint={vi.fn()}
        onDraftCloseContour={vi.fn()}
        onDraftDragVertex={vi.fn()}
        onDraftInsertVertex={vi.fn()}
        onDraftDeleteVertex={vi.fn()}
        onDraftPickArcVertex={vi.fn()}
      />,
    );
    expect(document.querySelector('canvas.canvas')).not.toBeNull();
    unmount();
  });
});
