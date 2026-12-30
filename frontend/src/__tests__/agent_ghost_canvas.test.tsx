import { afterEach, describe, expect, it, vi } from 'vitest';
import type { AgentGhost } from '../lib/agentProcess';
import type { Measurement, TemplateVariant } from '../api/types';
import { Canvas } from '../components/Canvas';
import { drawAgentGhost } from '../components/canvas/drawing';
import { render } from './test_utils';

function createRecordingContext() {
  const texts: string[] = [];
  const strokes: Array<{ strokeStyle: string; lineWidth: number }> = [];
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
  ctx.fill = () => undefined;
  ctx.stroke = () => {
    strokes.push({ strokeStyle: state.strokeStyle, lineWidth: state.lineWidth });
  };
  ctx.fillText = (text: string) => {
    texts.push(text);
  };
  ctx.measureText = (text: string) => ({ width: String(text).length * 7 });
  return { ctx: ctx as unknown as CanvasRenderingContext2D, texts, strokes };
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
  it('draws candidate contour, endplate, label with score and movement trail', () => {
    const { ctx, texts } = createRecordingContext();
    drawAgentGhost(ctx, makeGhost({ score: 0.42 }), template, view, project, {
      anchor: null,
    });
    const label = texts.join(' ');
    expect(label).toContain('AI L3');
    expect(label).toContain('×0.31');
    expect(label).toContain('12°');
    expect(label).toContain('拟合');
    expect(label).toContain('score 0.42');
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
    expect(missing.texts.join(' ')).toContain('endplate_not_visible');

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
    expect(conflict.texts.join(' ')).toContain('manual draft exists');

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
