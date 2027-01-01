import { act } from 'react';
import { describe, expect, it, vi, afterEach } from 'vitest';
import { SelectionComposer } from '../components/SelectionComposer';
import { Canvas } from '../components/Canvas';
import { placeSelectionOverlay } from '../lib/canvasOverlay';
import type { AgentJobSnapshot, Measurement } from '../api/types';
import { click, findButton, flush, render, setInputValue } from './test_utils';

function makeMeasurement(overrides: Partial<Measurement> = {}): Measurement {
  return {
    vertebra: 'L3',
    contour: [
      [20, 20],
      [80, 20],
      [80, 70],
      [20, 70],
    ],
    centroid: [50, 45],
    angle_deg: 5,
    sign: 1,
    area_px2: 2400,
    review_state: 'draft',
    source: 'llm:test',
    template_version: 1,
    template_source: 'tpl.jpg',
    ...overrides,
  };
}

function makeRunningJob(overrides: Partial<AgentJobSnapshot> = {}): AgentJobSnapshot {
  return {
    id: 'job_adjust',
    subject: '0001',
    series: 'high',
    frame: 'f1.jpg',
    repeat: null,
    task: 'adjust_annotation',
    vertebra: 'L3',
    instruction: '向右移动一点',
    status: 'running',
    created_at: 1,
    started_at: 2,
    finished_at: null,
    step: 1,
    max_steps: 8,
    cancel_requested: false,
    progress: 0.1,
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

function baseProps(overrides: Partial<React.ComponentProps<typeof SelectionComposer>> = {}) {
  return {
    subject: '0001',
    series: 'high',
    frame: 'f1.jpg',
    activeRepeat: null,
    vertebra: 'L3' as const,
    measurement: makeMeasurement(),
    runningJob: null,
    starting: false,
    onSend: vi.fn(async () => null),
    ...overrides,
  };
}

const canvasBaseProps = {
  context: null,
  subject: '0001',
  series: 'high',
  frame: 'f1.jpg',
  selected: 'L3' as const,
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

describe('SelectionComposer', () => {
  it('shows an editable capsule for AI drafts and submits adjust_annotation with scope', async () => {
    const onSend = vi.fn(async () => null);
    const { unmount } = render(
      <SelectionComposer
        {...baseProps({ activeRepeat: 'R2', onSend })}
      />,
    );
    const input = document.querySelector<HTMLInputElement>(
      'input[aria-label="告诉 AI 如何调整 L3"]',
    );
    expect(input).not.toBeNull();
    expect(input?.placeholder).toBe('告诉 AI 如何调整 L3…');
    const send = findButton('发送 L3 调整说明') as HTMLButtonElement;
    expect(send?.disabled).toBe(true);

    setInputValue(input, '  向上移动一点  ');
    expect(send?.disabled).toBe(false);
    await flush();
    click(send);
    await flush();
    expect(onSend).toHaveBeenCalledWith({
      subject: '0001',
      series: 'high',
      frame: 'f1.jpg',
      task: 'adjust_annotation',
      vertebra: 'L3',
      instruction: '向上移动一点',
      repeat: 'R2',
    });
    expect(input?.value).toBe('');
    unmount();
  });

  it('supports Enter to send and Shift+Enter without sending', async () => {
    const onSend = vi.fn(async () => null);
    const { unmount } = render(<SelectionComposer {...baseProps({ onSend })} />);
    const input = document.querySelector<HTMLInputElement>(
      'input[aria-label="告诉 AI 如何调整 L3"]',
    );
    setInputValue(input, '向右旋转 2 度');
    act(() => {
      input?.dispatchEvent(
        new KeyboardEvent('keydown', {
          key: 'Enter',
          shiftKey: true,
          bubbles: true,
          cancelable: true,
        }),
      );
    });
    expect(onSend).not.toHaveBeenCalled();
    act(() => {
      input?.dispatchEvent(
        new KeyboardEvent('keydown', {
          key: 'Enter',
          bubbles: true,
          cancelable: true,
        }),
      );
    });
    await flush();
    expect(onSend).toHaveBeenCalledTimes(1);
    unmount();
  });

  it('keeps the input and shows backend errors inline', async () => {
    const onSend = vi.fn(async () => '只有 AI 草稿可以调整');
    const { unmount } = render(<SelectionComposer {...baseProps({ onSend })} />);
    const input = document.querySelector<HTMLInputElement>(
      'input[aria-label="告诉 AI 如何调整 L3"]',
    );
    setInputValue(input, '放大一点');
    click(findButton('发送 L3 调整说明'));
    await flush();
    const alert = document.querySelector('[role="alert"]');
    expect(alert?.textContent).toContain('只有 AI 草稿可以调整');
    expect(input?.value).toBe('放大一点');
    unmount();
  });

  it('locks confirmed and manual drafts with readable reasons', () => {
    const confirmed = render(
      <SelectionComposer
        {...baseProps({
          measurement: makeMeasurement({ review_state: 'confirmed', source: 'llm:test' }),
        })}
      />,
    );
    expect(document.body.textContent).toContain('已确认，AI 不可覆盖');
    expect(document.querySelector('input')).toBeNull();
    expect(document.querySelector('.selection-composer.is-locked svg')).not.toBeNull();
    confirmed.unmount();

    const manual = render(
      <SelectionComposer
        {...baseProps({
          measurement: makeMeasurement({ review_state: 'draft', source: 'human' }),
        })}
      />,
    );
    expect(document.body.textContent).toContain('人工草稿，AI 不可覆盖');
    expect(document.querySelector('input')).toBeNull();
    manual.unmount();

    const missing = render(
      <SelectionComposer {...baseProps({ measurement: null })} />,
    );
    expect(document.querySelector('.selection-composer')).toBeNull();
    missing.unmount();
  });

  it('shows running/paused status and disables sending while another job runs', async () => {
    const running = render(
      <SelectionComposer {...baseProps({ runningJob: makeRunningJob() })} />,
    );
    expect(document.body.textContent).toContain('AI 正在调整 L3…');
    expect(document.querySelector('input')).toBeNull();
    running.unmount();

    const paused = render(
      <SelectionComposer
        {...baseProps({ runningJob: makeRunningJob({ paused: true }) })}
      />,
    );
    expect(document.body.textContent).toContain('AI 已暂停 · L3');
    paused.unmount();

    const onSend = vi.fn(async () => null);
    const other = render(
      <SelectionComposer
        {...baseProps({
          runningJob: makeRunningJob({ task: 'annotate_frame', vertebra: null }),
          onSend,
        })}
      />,
    );
    const input = document.querySelector<HTMLInputElement>(
      'input[aria-label="告诉 AI 如何调整 L3"]',
    );
    setInputValue(input, '移动');
    expect(findButton('发送 L3 调整说明')?.disabled).toBe(true);
    expect(document.body.textContent).toContain('已有 AI 任务运行中，完成后再调整');
    act(() => {
      input?.dispatchEvent(
        new KeyboardEvent('keydown', { key: 'Enter', bubbles: true, cancelable: true }),
      );
    });
    await flush();
    expect(onSend).not.toHaveBeenCalled();
    expect(document.querySelector('[role="alert"]')?.textContent).toContain(
      '已有 AI 助手任务正在运行',
    );
    other.unmount();
  });
});

describe('selection overlay anchoring', () => {
  it('places the capsule near the contour and clamps inside the canvas', () => {
    const right = placeSelectionOverlay({
      anchorBox: { minX: 100, minY: 80, maxX: 160, maxY: 140 },
      canvasWidth: 500,
      canvasHeight: 400,
      overlayWidth: 290,
      overlayHeight: 44,
    });
    expect(right.placement).toBe('right');
    expect(right.left).toBeGreaterThanOrEqual(8);
    expect(right.left + 290).toBeLessThanOrEqual(500 - 8);

    const edge = placeSelectionOverlay({
      anchorBox: { minX: 430, minY: 380, maxX: 490, maxY: 395 },
      canvasWidth: 500,
      canvasHeight: 400,
      overlayWidth: 290,
      overlayHeight: 44,
    });
    expect(edge.left).toBeGreaterThanOrEqual(8);
    expect(edge.left + 290).toBeLessThanOrEqual(500 - 8);
    expect(edge.top).toBeGreaterThanOrEqual(8);
    expect(edge.top + 44).toBeLessThanOrEqual(400 - 8);
  });

  it('renders the composer inside the canvas wrapper', () => {
    vi.spyOn(HTMLCanvasElement.prototype, 'getContext').mockReturnValue(null);
    const measurement = makeMeasurement();
    const { unmount } = render(
      <Canvas
        {...canvasBaseProps}
        context={{
          subject: '0001',
          series: 'high',
          frame: 'f1.jpg',
          frame_index: 0,
          frame_count: 1,
          templates: {},
          frame_detail: { vertebrae: { L3: measurement }, missing: {} },
        }}
        selectionComposer={<div className="test-composer">composer</div>}
      />,
    );
    const anchor = document.querySelector(
      '.canvas-wrap .selection-composer-anchor .test-composer',
    );
    expect(anchor).not.toBeNull();
    expect(anchor?.textContent).toBe('composer');
    unmount();
  });
});
