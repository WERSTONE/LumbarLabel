import { afterEach, describe, expect, it, vi } from 'vitest';
import type {
  AgentJobSnapshot,
  AgentToolEvent,
  Measurement,
  TemplateVariant,
} from '../api/types';
import {
  adjustActivityText,
  adjustStatusLabel,
  extractAdjustPreview,
  flashFromFinishedJob,
  interpolateAdjustTransform,
  resolveActiveAdjust,
} from '../lib/agentAdjust';
import {
  drawAdjustHighlight,
  type AdjustDrawModel,
} from '../components/canvas/drawing';
import { Canvas } from '../components/Canvas';
import { render } from './test_utils';

function makeJob(overrides: Partial<AgentJobSnapshot> = {}): AgentJobSnapshot {
  return {
    id: 'job_adjust',
    subject: '0001',
    series: 'high',
    frame: 'f1.jpg',
    repeat: null,
    task: 'adjust_annotation',
    vertebra: 'L3',
    instruction: '向上移动 2 像素',
    status: 'running',
    created_at: 1,
    started_at: 2,
    finished_at: null,
    step: 2,
    max_steps: 8,
    cancel_requested: false,
    progress: 0.2,
    events: [],
    next_seq: 1,
    result: {
      drafts: [],
      missing: [],
      warnings: [],
      message: '',
      usage: { prompt_tokens: 0, completion_tokens: 0, total_tokens: 0 },
      history_recorded: false,
      history_label: null,
    },
    error: null,
    preview_version: 0,
    has_preview: false,
    ...overrides,
  };
}

function toolEvent(
  seq: number,
  data: Record<string, unknown>,
  overrides: Partial<AgentToolEvent> = {},
): AgentToolEvent {
  return {
    seq,
    kind: 'tool',
    name: typeof data.tool === 'string' ? data.tool : 'tool',
    title: '步骤',
    detail: '',
    status: 'done',
    time: seq,
    data,
    ...overrides,
  };
}

const baseCandidate = {
  vertebra: 'L3',
  cx: 300,
  cy: 552,
  lam: 0.31,
  phi_deg: 0,
  template_version: 2,
  template_source: 'tpl.jpg',
};

const scope = {
  subject: '0001',
  series: 'high',
  frame: 'f1.jpg',
  repeat: null,
};

const measurement: Measurement = {
  vertebra: 'L3',
  contour: [
    [10, 10],
    [40, 10],
    [40, 40],
    [10, 40],
  ],
  centroid: [25, 25],
  angle_deg: 0,
  sign: 1,
  area_px2: 900,
  review_state: 'draft',
  source: 'llm:test',
  template_version: 2,
  template_source: 'tpl.jpg',
};

const template: TemplateVariant = {
  vertebra: 'L3',
  version: 2,
  source_image: 'tpl.jpg',
  active: true,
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

function createRecordingContext() {
  const texts: string[] = [];
  const strokes: Array<{ strokeStyle: string; lineWidth: number }> = [];
  const state = { fillStyle: '', strokeStyle: '', lineWidth: 1 };
  const ctx: Record<string, unknown> = { canvas: { width: 800, height: 600 } };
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

afterEach(() => {
  vi.unstubAllGlobals();
  vi.restoreAllMocks();
  document.body.innerHTML = '';
});

describe('resolveActiveAdjust', () => {
  it('maps matching running adjust jobs and selects the latest target preview', () => {
    const events = [
      toolEvent(1, {
        action: 'fit',
        tool: 'fit_template',
        frame: 'f1.jpg',
        series: 'high',
        vertebra: 'L3',
        before: baseCandidate,
        transform: { ...baseCandidate, cx: 305, cy: 548, lam: 0.32, phi_deg: 2 },
        fit: { score: 0.5 },
      }),
      toolEvent(2, {
        action: 'transform',
        tool: 'adjust_candidate',
        frame: 'f1.jpg',
        series: 'high',
        vertebra: 'L3',
        before: { ...baseCandidate, cx: 305, cy: 548, lam: 0.32, phi_deg: 2 },
        transform: { ...baseCandidate, cx: 310, cy: 540, lam: 0.33, phi_deg: 4 },
        delta: { dx: 5, dy: -8, scale_factor: 1.03, rotate_deg: 2 },
      }),
      toolEvent(3, {
        action: 'transform',
        tool: 'adjust_candidate',
        frame: 'f1.jpg',
        series: 'high',
        vertebra: 'L4',
        transform: { ...baseCandidate, vertebra: 'L4', cx: 900, cy: 900 },
      }),
      toolEvent(4, {
        action: 'transform',
        tool: 'adjust_candidate',
        frame: 'f1.jpg',
        series: 'high',
        vertebra: 'L3',
        transform: { ...baseCandidate, cx: 1, cy: 1 },
      }, { status: 'error', data: { action: 'transform', tool: 'adjust_candidate', frame: 'f1.jpg', series: 'high', vertebra: 'L3', transform: { ...baseCandidate, cx: 1, cy: 1 }, status: 'error' } }),
      toolEvent(5, {
        action: 'transform',
        tool: 'adjust_candidate',
        frame: 'f2.jpg',
        series: 'high',
        vertebra: 'L3',
        transform: { ...baseCandidate, cx: 999, cy: 999 },
      }),
    ];
    const highlight = resolveActiveAdjust(makeJob({ events }), scope);
    expect(highlight).not.toBeNull();
    expect(highlight?.vertebra).toBe('L3');
    expect(highlight?.instruction).toBe('向上移动 2 像素');
    expect(highlight?.preview).toMatchObject({
      seq: 2,
      action: 'transform',
      transform: { cx: 310, cy: 540, lam: 0.33, phi_deg: 4 },
      before: { cx: 305, cy: 548, lam: 0.32, phi_deg: 2 },
      delta: { dx: 5, dy: -8, scale_factor: 1.03, rotate_deg: 2 },
      templateVersion: 2,
      templateSource: 'tpl.jpg',
    });
    expect(highlight && adjustStatusLabel(highlight)).toBe('AI 调整中 · L3');
    expect(highlight && adjustActivityText(highlight)).toBe('应用调整');
    expect(highlight?.eventCount).toBe(2);
  });

  it('handles paused state, fit activity, and missing preview', () => {
    const job = makeJob({
      paused: true,
      events: [
        toolEvent(1, {
          action: 'fit',
          tool: 'fit_template',
          frame: 'f1.jpg',
          series: 'high',
          vertebra: 'L3',
          transform: { ...baseCandidate, cx: 320, cy: 550 },
        }),
      ],
    });
    const highlight = resolveActiveAdjust(job, scope);
    expect(highlight?.paused).toBe(true);
    expect(highlight?.pausing).toBe(false);
    expect(highlight && adjustStatusLabel(highlight)).toBe('AI 已暂停 · L3');
    expect(highlight && adjustActivityText(highlight)).toBe('拟合调整');

    const noPreview = resolveActiveAdjust(makeJob({ events: [] }), scope);
    expect(noPreview?.preview).toBeNull();
    expect(noPreview && adjustActivityText(noPreview)).toBe('正在检查');
    expect(extractAdjustPreview([], makeJob()).preview).toBeNull();
  });

  it('rejects jobs that are not queued/running or do not match the view scope', () => {
    expect(resolveActiveAdjust(makeJob({ status: 'completed' }), scope)).toBeNull();
    expect(resolveActiveAdjust(makeJob({ task: 'annotate_frame' }), scope)).toBeNull();
    expect(resolveActiveAdjust(makeJob({ frame: 'f2.jpg' }), scope)).toBeNull();
    expect(resolveActiveAdjust(makeJob({ series: 'low' }), scope)).toBeNull();
    expect(resolveActiveAdjust(makeJob({ subject: '0002' }), scope)).toBeNull();
    expect(resolveActiveAdjust(makeJob({ repeat: 'R2' }), scope)).toBeNull();
    expect(resolveActiveAdjust(makeJob({ vertebra: null }), scope)).toBeNull();
    expect(resolveActiveAdjust(makeJob({ status: 'queued' }), scope)).not.toBeNull();
  });
});

describe('adjust transform interpolation and flash', () => {
  it('interpolates translation/scale/rotation including shortest angle wrap', () => {
    const mid = interpolateAdjustTransform(
      { cx: 0, cy: 0, lam: 1, phi_deg: 170, angle_deg: 170 },
      { cx: 10, cy: -20, lam: 2, phi_deg: 190, angle_deg: 190 },
      0.5,
    );
    expect(mid.cx).toBeCloseTo(5);
    expect(mid.cy).toBeCloseTo(-10);
    expect(mid.lam).toBeCloseTo(1.5);
    expect(mid.phi_deg).toBeGreaterThan(179);
    expect(mid.phi_deg).toBeLessThan(181);
    const wrap = interpolateAdjustTransform(
      { cx: 0, cy: 0, lam: 1, phi_deg: 350 },
      { cx: 0, cy: 0, lam: 1, phi_deg: 10 },
      0.5,
    );
    expect(Math.abs(wrap.phi_deg)).toBeLessThan(1e-6);
  });

  it('creates a completion flash only for successful adjust jobs', () => {
    expect(flashFromFinishedJob(makeJob({ status: 'completed' }))).toEqual({
      id: 'job_adjust',
      subject: '0001',
      series: 'high',
      frame: 'f1.jpg',
      vertebra: 'L3',
      repeat: null,
    });
    expect(flashFromFinishedJob(makeJob({ status: 'cancelled' }))).toBeNull();
    expect(flashFromFinishedJob(makeJob({ status: 'failed' }))).toBeNull();
    expect(
      flashFromFinishedJob(makeJob({ status: 'completed', task: 'annotate_frame' })),
    ).toBeNull();
  });
});

describe('drawAdjustHighlight', () => {
  const view = { scale: 1, tx: 0, ty: 0 };
  const project = (x: number, y: number): [number, number] => [x, y];

  it('draws breathing, paused and done states with distinct labels/colors', () => {
    const activeModel: AdjustDrawModel = {
      vertebra: 'L3',
      state: 'active',
      phase: 0.25,
      previewTransform: { cx: 30, cy: 30, lam: 1, phi_deg: 0 },
      beforeTransform: { cx: 20, cy: 20, lam: 1, phi_deg: 0 },
      template,
      measurement,
    };
    const active = createRecordingContext();
    drawAdjustHighlight(active.ctx, activeModel, view, project);
    expect(active.texts.join(' ')).toContain('AI 调整中 · L3');
    expect(active.strokes.some((stroke) => stroke.strokeStyle.includes('56, 189, 248'))).toBe(
      true,
    );

    const paused = createRecordingContext();
    drawAdjustHighlight(
      paused.ctx,
      { ...activeModel, state: 'paused' },
      view,
      project,
    );
    expect(paused.texts.join(' ')).toContain('AI 已暂停 · L3');
    expect(paused.strokes.some((stroke) => stroke.strokeStyle.includes('255, 176, 32'))).toBe(
      true,
    );

    const done = createRecordingContext();
    drawAdjustHighlight(
      done.ctx,
      { ...activeModel, state: 'done', previewTransform: null, beforeTransform: null },
      view,
      project,
    );
    expect(done.texts.join(' ')).toContain('AI 调整完成 · L3');
    expect(done.strokes.some((stroke) => stroke.strokeStyle.includes('48, 209, 88'))).toBe(
      true,
    );
  });

  it('falls back to the original measurement when no preview transform exists', () => {
    const recording = createRecordingContext();
    drawAdjustHighlight(
      recording.ctx,
      { vertebra: 'L3', state: 'active', measurement, template },
      view,
      project,
    );
    expect(recording.texts.join(' ')).toContain('AI 调整中 · L3');
  });
});

describe('Canvas active adjust status', () => {
  it('shows the adjust pill with activity state for the current frame', () => {
    vi.spyOn(HTMLCanvasElement.prototype, 'getContext').mockReturnValue(null);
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
        selected="L3"
        overlay
        invert={false}
        crosshair={false}
        onionSkin={false}
        labelMode="full"
        imageMode="enhanced"
        candidate={null}
        templateDraft={null}
        activeRepeat={null}
        imageNonce={0}
        contextLoading={false}
        contextError={null}
        onRetryContext={vi.fn()}
        onSelect={vi.fn()}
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
        adjustHighlight={{
          jobId: 'job_adjust',
          subject: '0001',
          series: 'high',
          frame: 'f1.jpg',
          vertebra: 'L3',
          repeat: null,
          paused: false,
          pausing: false,
          instruction: '向上移动 2 像素',
          preview: null,
          eventCount: 0,
        }}
      />,
    );
    const pill = document.querySelector('.canvas-pill.adjust-pill');
    expect(pill).not.toBeNull();
    expect(pill?.textContent).toContain('AI 调整中 · L3');
    expect(pill?.textContent).toContain('正在检查');
    unmount();
  });
});
