import { act } from 'react';
import { afterEach, describe, expect, it, vi } from 'vitest';
import type { AgentConfig, AgentJobSnapshot, AgentToolEvent } from '../api/types';
import { AgentPanel } from '../components/AgentPanel';
import { click, findButton, render } from './test_utils';

const config: AgentConfig = {
  enabled: true,
  configured: true,
  provider: 'openai',
  base_url: 'https://api.openai.com/v1',
  model: 'gpt-4.1-mini',
  has_api_key: true,
  key_source: 'file',
  max_steps: 12,
  timeout_s: 60,
};

const events: AgentToolEvent[] = [
  {
    seq: 1,
    kind: 'tool',
    name: 'render_template',
    title: '选择模板',
    detail: '',
    status: 'done',
    time: 1,
    data: {
      action: 'select_template',
      frame: 'f1.jpg',
      vertebra: 'L1',
      template_version: 2,
      preview_version: 3,
    },
  },
  {
    seq: 2,
    kind: 'tool',
    name: 'fit_template',
    title: '拟合模板',
    detail: 'score 0.42',
    status: 'done',
    time: 2,
    data: {
      action: 'fit',
      frame: 'f1.jpg',
      vertebra: 'L3',
      transform: { vertebra: 'L3', cx: 300, cy: 552, lam: 0.31, phi_deg: 12 },
      fit: { score: 0.42 },
      preview_version: 4,
    },
  },
  {
    seq: 3,
    kind: 'tool',
    name: 'save_draft',
    title: '保存草稿',
    detail: 'manual draft exists',
    status: 'error',
    time: 3,
    data: {
      action: 'save_draft',
      frame: 'f1.jpg',
      vertebra: 'L3',
      conflict: 'manual_draft',
      message: 'manual draft exists',
    },
  },
];

function makeJob(overrides: Partial<AgentJobSnapshot> = {}): AgentJobSnapshot {
  return {
    id: 'job_1',
    subject: '0001',
    series: 'high',
    frame: 'f1.jpg',
    repeat: null,
    task: 'annotate_frame',
    vertebra: null,
    status: 'completed',
    created_at: 1,
    started_at: 2,
    finished_at: 3,
    step: 3,
    max_steps: 12,
    cancel_requested: false,
    progress: 1,
    events,
    next_seq: 4,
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

function panelProps(overrides: Partial<React.ComponentProps<typeof AgentPanel>> = {}) {
  const job = makeJob();
  return {
    subject: '0001',
    series: 'high',
    frame: 'f1.jpg',
    frames: [
      { name: 'f1.jpg', stem: 'f1', status: 'draft' as const },
      { name: 'f2.jpg', stem: 'f2', status: 'none' as const },
    ],
    repeat: null,
    vertebra: 'L3' as const,
    config,
    configLoading: false,
    configError: null,
    job,
    starting: false,
    error: null,
    pollError: null,
    onRetryPoll: vi.fn(),
    onRetryConfig: vi.fn(),
    onOpenSettings: vi.fn(),
    onStart: vi.fn(async () => null),
    onCancel: vi.fn(),
    onJump: vi.fn(),
    onUndoJob: vi.fn(),
    canUndoJob: false,
    recentJobs: [job],
    onSelectJob: vi.fn(),
    onClearJob: vi.fn(),
    ...overrides,
  };
}

afterEach(() => {
  vi.unstubAllGlobals();
  document.body.innerHTML = '';
});

describe('AgentPanel process timeline', () => {
  it('renders every step, previews with version, and highlights conflicts', () => {
    const { unmount } = render(<AgentPanel {...panelProps()} />);
    expect(document.body.textContent).toContain('操作过程');
    const rows = document.querySelectorAll('.agent-process-step');
    expect(rows).toHaveLength(3);
    expect(document.querySelectorAll('.agent-step-title')[0]?.textContent).toBe(
      '选择模板 L1 v2',
    );
    expect(document.querySelectorAll('.agent-step-title')[1]?.textContent).toBe(
      '拟合 L3 (score 0.42)',
    );
    const thumb = document.querySelector<HTMLImageElement>('.agent-process-thumb');
    expect(thumb?.getAttribute('src')).toContain('/api/agent/jobs/job_1/preview');
    expect(thumb?.getAttribute('src')).toContain('v=3');
    const errorRow = document.querySelector('.agent-process-step.is-error.is-conflict');
    expect(errorRow).not.toBeNull();
    expect(errorRow?.textContent).toContain('与人工草稿冲突');
    expect(document.querySelector('.agent-process-step.is-active .agent-step-title')?.textContent).toBe(
      '保存草稿 L3',
    );
    unmount();
  });

  it('selects steps, navigates previous/next, and returns to live', () => {
    const onSelectStepSeq = vi.fn();
    const first = render(
      <AgentPanel {...panelProps({ onSelectStepSeq })} />,
    );
    click(document.querySelectorAll<HTMLButtonElement>('.agent-process-step-btn')[0]);
    expect(onSelectStepSeq).toHaveBeenLastCalledWith(1);
    click(findButton('上一步'));
    expect(onSelectStepSeq).toHaveBeenLastCalledWith(2);
    expect(findButton('下一步')?.disabled).toBe(true);
    expect(findButton('实时')?.disabled).toBe(true);
    first.unmount();

    const second = render(
      <AgentPanel
        {...panelProps({ selectedStepSeq: 2, onSelectStepSeq })}
      />,
    );
    expect(
      document.querySelector('.agent-process-step-btn[aria-current="step"]')?.textContent,
    ).toContain('拟合 L3');
    click(findButton('上一步'));
    expect(onSelectStepSeq).toHaveBeenLastCalledWith(1);
    click(findButton('下一步'));
    expect(onSelectStepSeq).toHaveBeenLastCalledWith(3);
    click(findButton('实时'));
    expect(onSelectStepSeq).toHaveBeenLastCalledWith(null);
    second.unmount();
  });

  it('toggles process visibility and follow mode, keeping the header visible when hidden', () => {
    const onToggleShowProcess = vi.fn();
    const onToggleFollowAgent = vi.fn();
    const { unmount } = render(
      <AgentPanel
        {...panelProps({
          showProcess: false,
          onToggleShowProcess,
          followAgent: false,
          onToggleFollowAgent,
        })}
      />,
    );
    expect(document.querySelector('.agent-process')).not.toBeNull();
    expect(document.querySelector('.agent-process-list')).toBeNull();
    const inputs = document.querySelectorAll<HTMLInputElement>(
      '.agent-process-toggle input',
    );
    expect(inputs).toHaveLength(2);
    click(inputs[0]);
    expect(onToggleShowProcess).toHaveBeenCalledWith(true);
    click(inputs[1]);
    expect(onToggleFollowAgent).toHaveBeenCalledWith(true);
    unmount();
  });
});

describe('AgentPanel running controls and paused state', () => {
  it('shows paused label and pause/resume, stop, takeover callbacks', () => {
    const onPause = vi.fn();
    const onResume = vi.fn();
    const onCancel = vi.fn();
    const onTakeover = vi.fn();
    const running = makeJob({ status: 'running', paused: true, events: [] });
    const first = render(
      <AgentPanel
        {...panelProps({
          job: running,
          recentJobs: [running],
          onPause,
          onResume,
          onCancel,
          onTakeover,
        })}
      />,
    );
    expect(document.querySelector('.agent-status.is-paused')?.textContent).toContain(
      '已暂停',
    );
    expect(findButton('继续')).not.toBeNull();
    click(findButton('继续'));
    expect(onResume).toHaveBeenCalledTimes(1);
    click(findButton('停止'));
    expect(onCancel).toHaveBeenCalledTimes(1);
    click(findButton('接管'));
    expect(onTakeover).toHaveBeenCalledTimes(1);
    first.unmount();

    const active = makeJob({ status: 'running', paused: false, events: [] });
    const second = render(
      <AgentPanel
        {...panelProps({
          job: active,
          recentJobs: [active],
          onPause,
          onResume,
          onCancel,
          onTakeover,
        })}
      />,
    );
    expect(findButton('暂停')).not.toBeNull();
    click(findButton('暂停'));
    expect(onPause).toHaveBeenCalledTimes(1);
    second.unmount();
  });

  it('disables pause and stop while cancellation is requested', () => {
    const running = makeJob({
      status: 'running',
      cancel_requested: true,
      events: [],
    });
    const { unmount } = render(
      <AgentPanel
        {...panelProps({
          job: running,
          recentJobs: [running],
          onPause: vi.fn(),
          onResume: vi.fn(),
        })}
      />,
    );
    expect(findButton('暂停')?.disabled).toBe(true);
    expect(findButton('停止中')?.disabled).toBe(true);
    unmount();
  });

  it('shows paused status and controls for a foreign active job', () => {
    const foreign = makeJob({
      id: 'job_foreign',
      subject: '0002',
      frame: 'x.jpg',
      status: 'running',
      paused: true,
      events: [],
    });
    const completed = makeJob({ status: 'completed' });
    const onResume = vi.fn();
    const onCancel = vi.fn();
    const onTakeover = vi.fn();
    const { unmount } = render(
      <AgentPanel
        {...panelProps({
          job: completed,
          recentJobs: [completed],
          activeJob: foreign,
          onPause: vi.fn(),
          onResume,
          onCancel,
          onTakeover,
        })}
      />,
    );
    const banner = document.querySelector('.agent-foreign-job');
    expect(banner?.textContent).toContain('已暂停');
    expect(findButton('继续')).not.toBeNull();
    click(findButton('继续'));
    expect(onResume).toHaveBeenCalledTimes(1);
    click(findButton('停止'));
    expect(onCancel).toHaveBeenCalledTimes(1);
    click(findButton('接管'));
    expect(onTakeover).toHaveBeenCalledTimes(1);
    unmount();
  });
});


describe('AgentPanel timeline polish and pending states', () => {
  it('groups steps by optional model round with step indexes and action kinds', () => {
    const roundEvents: AgentToolEvent[] = [
      {
        ...events[0],
        seq: 1,
        data: { ...events[0].data, round: 1 },
      },
      {
        ...events[1],
        seq: 2,
        data: { ...events[1].data, round: 1 },
      },
      {
        ...events[2],
        seq: 3,
        data: { ...events[2].data, round: 2 },
      },
    ];
    const job = makeJob({ events: roundEvents });
    const { unmount } = render(<AgentPanel {...panelProps({ job })} />);
    const headers = Array.from(document.querySelectorAll('.agent-round-header'));
    expect(headers.map((item) => item.textContent?.trim())).toEqual(['第 1 轮']);
    expect(document.querySelector('.agent-step-round')?.textContent).toBe('R2');
    expect(document.querySelectorAll('.agent-process-step')).toHaveLength(3);
    expect(document.querySelectorAll('.agent-step-index')[0]?.textContent).toBe('1');
    expect(document.querySelectorAll('.agent-process-step')[0]?.className).toContain(
      'is-kind-render',
    );
    expect(document.querySelectorAll('.agent-process-step')[1]?.className).toContain(
      'is-kind-fit',
    );
    expect(document.querySelectorAll('.agent-process-step')[2]?.className).toContain(
      'is-kind-error',
    );
    expect(document.querySelector('.agent-step-flag')?.textContent).toBe('当前');
    unmount();
  });

  it('falls back to placeholders when timeline or main preview images fail', () => {
    const job = makeJob({ has_preview: true, preview_version: 7 });
    const { unmount } = render(<AgentPanel {...panelProps({ job })} />);
    const thumb = document.querySelector<HTMLImageElement>('.agent-process-thumb');
    expect(thumb).not.toBeNull();
    act(() => {
      thumb!.dispatchEvent(new Event('error'));
    });
    expect(
      document.querySelector('.agent-process-thumb.is-fallback')?.textContent,
    ).toContain('无预览');

    const preview = document.querySelector<HTMLImageElement>('.agent-preview img');
    expect(preview).not.toBeNull();
    act(() => {
      preview!.dispatchEvent(new Event('error'));
    });
    expect(
      document.querySelector('.agent-preview-fallback')?.textContent,
    ).toContain('预览不可用');
    unmount();
  });

  it('shows pausing state instead of paused until pause_pending clears', () => {
    const pausing = makeJob({
      status: 'running',
      paused: true,
      pause_pending: true,
      events: [],
    });
    const { unmount } = render(
      <AgentPanel
        {...panelProps({
          job: pausing,
          recentJobs: [pausing],
          onPause: vi.fn(),
          onResume: vi.fn(),
        })}
      />,
    );
    expect(document.querySelector('.agent-status.is-pausing')?.textContent).toContain(
      '暂停中…',
    );
    expect(findButton('继续')).toBeNull();
    const pendingButton = findButton('暂停中…');
    expect(pendingButton).not.toBeNull();
    expect(pendingButton?.disabled).toBe(true);
    unmount();
  });

  it('disables the pause button while the pause request is in flight', async () => {
    let resolvePause: () => void = () => undefined;
    const onPause = vi.fn(
      () =>
        new Promise<void>((resolve) => {
          resolvePause = resolve;
        }),
    );
    const running = makeJob({ status: 'running', paused: false, events: [] });
    const { unmount } = render(
      <AgentPanel
        {...panelProps({
          job: running,
          recentJobs: [running],
          onPause,
          onResume: vi.fn(),
        })}
      />,
    );
    click(findButton('暂停'));
    expect(onPause).toHaveBeenCalledTimes(1);
    expect(findButton('暂停中…')?.disabled).toBe(true);
    await act(async () => {
      resolvePause();
      await Promise.resolve();
      await Promise.resolve();
    });
    expect(findButton('暂停')?.disabled).toBe(false);
    unmount();
  });

  it('shows concise Chinese conflict warnings without raw API wording', () => {
    const base = makeJob();
    const raw =
      '已确认记录未覆盖：refusing to overwrite confirmed annotation(s): L1: confirmed measurement; pass overwrite_confirmed=True to override explicitly';
    const job = makeJob({
      result: { ...base.result, warnings: [raw] },
    });
    const { unmount } = render(<AgentPanel {...panelProps({ job })} />);
    const warning = document.querySelector('.agent-warning');
    expect(warning?.textContent).toContain('L1 为已确认记录，AI 未覆盖');
    expect(warning?.textContent).not.toContain('overwrite_confirmed');
    expect(warning?.getAttribute('title')).toBe(
      '已确认记录未覆盖：L1 为已确认记录，AI 未覆盖',
    );
    unmount();
  });

  it('localizes missing reason codes in timeline detail and tooltip', () => {
    const missingEvent: AgentToolEvent = {
      seq: 1,
      kind: 'tool',
      name: 'mark_missing',
      title: '标记缺失',
      detail: 'S1 · out_of_view',
      status: 'done',
      time: 1,
      data: {
        action: 'mark_missing',
        frame: 'f1.jpg',
        vertebra: 'S1',
        reason: 'out_of_view',
        status: 'done',
      },
    };
    const job = makeJob({ events: [missingEvent] });
    const { unmount } = render(<AgentPanel {...panelProps({ job })} />);
    const row = document.querySelector('.agent-process-step');
    expect(row?.textContent).toContain('出视野');
    expect(row?.textContent).not.toContain('out_of_view');
    const button = row?.querySelector('.agent-process-step-btn');
    expect(button?.getAttribute('title')).toContain('出视野');
    expect(button?.getAttribute('title')).not.toContain('out_of_view');
    unmount();
  });

  it('offers a button to view the job frame when the current frame differs', () => {
    const job = makeJob({ frame: 'f1.jpg' });
    const onViewFrame = vi.fn();
    const { unmount } = render(
      <AgentPanel
        {...panelProps({ job, frame: 'f2.jpg', onViewFrame })}
      />,
    );
    const frameButton = [...document.querySelectorAll<HTMLButtonElement>('button')].find(
      (item) => item.classList.contains('agent-job-frame-btn'),
    );
    expect(frameButton?.textContent).toContain('任务帧 f1.jpg');
    expect(frameButton).toBeTruthy();
    click(frameButton ?? null);
    expect(onViewFrame).toHaveBeenCalledWith(job);
    unmount();
  });
});

describe('AgentPanel observability and readable process rows', () => {
  it('shows R badges for single-step rounds even without detail or conflict', () => {
    const singleRounds: AgentToolEvent[] = [
      {
        seq: 1,
        kind: 'tool',
        name: 'render_frame',
        title: '观察帧',
        detail: '',
        status: 'done',
        time: 1,
        data: {
          action: 'observe_frame',
          frame: 'f0003.jpg',
          round: 1,
        },
      },
      {
        seq: 2,
        kind: 'tool',
        name: 'render_frame',
        title: '观察帧',
        detail: '',
        status: 'done',
        time: 2,
        data: {
          action: 'observe_frame',
          frame: 'f0004.jpg',
          round: 2,
        },
      },
    ];
    const job = makeJob({ events: singleRounds });
    const { unmount } = render(<AgentPanel {...panelProps({ job })} />);
    expect(document.querySelectorAll('.agent-round-header')).toHaveLength(0);
    const rounds = Array.from(document.querySelectorAll('.agent-step-round')).map(
      (item) => item.textContent,
    );
    expect(rounds).toEqual(['R1', 'R2']);
    const rows = document.querySelectorAll('.agent-process-step');
    expect(rows).toHaveLength(2);
    expect(rows[0].textContent).toContain('观察帧 f0003.jpg');
    unmount();
  });

  it('renders thumbnail and main preview skeletons until images load', () => {
    const job = makeJob({ has_preview: true, preview_version: 7 });
    const { unmount } = render(<AgentPanel {...panelProps({ job })} />);
    const firstRow = document.querySelector('.agent-process-step');
    expect(firstRow?.querySelector('.agent-process-thumb-slot.is-loading')).not.toBeNull();
    expect(firstRow?.querySelector('.agent-process-thumb-skeleton')).not.toBeNull();
    const thumb = firstRow?.querySelector<HTMLImageElement>('.agent-process-thumb');
    expect(thumb?.classList.contains('is-loaded')).toBe(false);
    act(() => {
      thumb!.dispatchEvent(new Event('load'));
    });
    expect(firstRow?.querySelector('.agent-process-thumb-slot.is-loaded')).not.toBeNull();
    expect(firstRow?.querySelector('.agent-process-thumb-skeleton')).toBeNull();
    expect(
      firstRow?.querySelector('.agent-process-thumb')?.classList.contains('is-loaded'),
    ).toBe(true);

    expect(document.querySelector('.agent-preview.is-loading')).not.toBeNull();
    expect(document.querySelector('.agent-preview-skeleton')?.textContent).toContain(
      '预览加载中',
    );
    const preview = document.querySelector<HTMLImageElement>('.agent-preview img');
    expect(preview).not.toBeNull();
    act(() => {
      preview!.dispatchEvent(new Event('load'));
    });
    expect(document.querySelector('.agent-preview.is-loaded')).not.toBeNull();
    expect(document.querySelector('.agent-preview-skeleton')).toBeNull();
    unmount();
  });

  it('shows terminal duration, token usage, round latencies and per-step timing', () => {
    const timedEvent: AgentToolEvent = {
      ...events[1],
      detail: 'score 0.42',
      data: {
        ...events[1].data,
        round: 1,
        model_ms: 5200,
        tool_ms: 300,
      },
    };
    const base = makeJob();
    const job = makeJob({
      started_at: 10,
      finished_at: 22.34,
      events: [timedEvent],
      result: {
        ...base.result,
        usage: { prompt_tokens: 200000, completion_tokens: 75000, total_tokens: 275000 },
        model_rounds: [
          { round: 1, model_ms: 5200, tool_ms: 300 },
          { round: 2, model_ms: 1000, tool_ms: 200 },
        ],
      },
    });
    const { unmount } = render(<AgentPanel {...panelProps({ job })} />);
    const metrics = document.querySelector('.agent-metrics');
    expect(metrics?.textContent).toContain('12.3s');
    expect(metrics?.textContent).toContain('27.5 万 tokens');
    expect(metrics?.textContent).toContain('模型 6.2s');
    expect(metrics?.textContent).toContain('工具 0.5s');
    const timing = document.querySelector('.agent-step-timing');
    expect(timing?.textContent).toBe('模型 5.2s · 工具 0.3s');
    const rowTitle = document.querySelector('.agent-process-step-btn')?.getAttribute('title');
    expect(rowTitle).toContain('模型 5.2s · 工具 0.3s');
    unmount();
  });

  it('hides metrics when duration and tokens are zero or missing', () => {
    const base = makeJob();
    const job = makeJob({
      started_at: 5,
      finished_at: 5,
      result: {
        ...base.result,
        usage: { prompt_tokens: 0, completion_tokens: 0, total_tokens: 0 },
      },
    });
    const { unmount } = render(<AgentPanel {...panelProps({ job })} />);
    expect(document.querySelector('.agent-metrics')).toBeNull();
    unmount();
  });

  it('shows plain guardrail errors as readable failures instead of conflicts', () => {
    const errorEvent: AgentToolEvent = {
      seq: 1,
      kind: 'tool',
      name: 'render_frame',
      title: '观察帧',
      detail: '已达到观察上限，请保存草稿或标记缺失',
      status: 'error',
      time: 1,
      data: {
        action: 'observe_frame',
        frame: 'f0003.jpg',
        status: 'error',
        message: '已达到观察上限，请保存草稿或标记缺失',
        round: 2,
      },
    };
    const job = makeJob({ events: [errorEvent] });
    const { unmount } = render(<AgentPanel {...panelProps({ job })} />);
    const row = document.querySelector('.agent-process-step');
    expect(row?.classList.contains('is-error')).toBe(true);
    expect(row?.classList.contains('is-conflict')).toBe(false);
    expect(row?.querySelector('.agent-step-kind')?.textContent).toBe('失败');
    const detail = row?.querySelector('.agent-step-detail');
    expect(detail?.textContent).toBe('已达到观察上限，请保存草稿或标记缺失');
    expect(detail?.getAttribute('title')).toContain('已达到观察上限');
    expect(row?.querySelector('.agent-process-step-btn')?.getAttribute('title')).toContain(
      '已达到观察上限',
    );
    expect(row?.querySelector('.agent-step-round')?.textContent).toBe('R2');
    unmount();
  });

  it('keeps the tool label out of the main title row and prioritizes title text', () => {
    const job = makeJob({
      events: [
        {
          ...events[0],
          name: 'render_frame',
          data: { action: 'observe_frame', frame: 'f0003.jpg', round: 1 },
          title: '观察帧',
          detail: '',
        },
      ],
    });
    const { unmount } = render(<AgentPanel {...panelProps({ job })} />);
    const titleRow = document.querySelector('.agent-process-title-row');
    expect(titleRow?.querySelector('.agent-process-tool')).toBeNull();
    expect(titleRow?.querySelector('.agent-step-title')?.textContent).toBe(
      '观察帧 f0003.jpg',
    );
    const metaRow = document.querySelector('.agent-step-meta-row');
    expect(metaRow?.querySelector('.agent-process-tool')?.textContent).toBe(
      'render_frame',
    );
    unmount();
  });

  it('renders lightweight markdown in review messages', () => {
    const base = makeJob();
    const job = makeJob({
      task: 'review',
      result: {
        ...base.result,
        message: '**L2** 未标注，请检查 `f0003`\n- 建议人工复核',
      },
    });
    const { unmount } = render(<AgentPanel {...panelProps({ job })} />);
    const message = document.querySelector('.agent-message');
    expect(message?.querySelector('strong')?.textContent).toBe('L2');
    expect(message?.querySelector('code.agent-md-code')?.textContent).toBe('f0003');
    expect(
      message?.querySelector('.agent-md-line.is-bullet')?.textContent,
    ).toContain('建议人工复核');
    unmount();
  });

  it('renders locate and bone enhancement rows with previews, metrics, and full warnings', () => {
    const locateWarning =
      'L4: low confidence (0.38, score 0.34); verify manually';
    const processEvents: AgentToolEvent[] = [
      {
        seq: 1,
        kind: 'tool',
        name: 'locate_vertebrae',
        title: '全局定位椎体',
        detail: '',
        status: 'done',
        time: 1,
        data: {
          action: 'locate',
          tool: 'locate_vertebrae',
          frame: 'f1.jpg',
          round: 1,
          preview_version: 8,
          model_ms: 1200,
          tool_ms: 800,
          candidates: [
            {
              vertebra: 'L1',
              cx: 280,
              cy: 320,
              lam: 0.31,
              phi_deg: 0,
              angle_deg: 8,
              sign: 1,
              score: 0.61,
              confidence: 0.92,
              source: 'global_localizer',
            },
            {
              vertebra: 'L2',
              cx: 290,
              cy: 430,
              lam: 0.31,
              phi_deg: 0,
              angle_deg: 12,
              sign: 1,
              score: 0.35,
              confidence: 0.4,
              source: 'global_localizer',
            },
          ],
          warnings: [locateWarning, locateWarning],
        },
      },
      {
        seq: 2,
        kind: 'tool',
        name: 'render_bone_enhanced',
        title: '骨增强视图',
        detail: '',
        status: 'done',
        time: 2,
        data: {
          action: 'observe_bone',
          tool: 'render_bone_enhanced',
          frame: 'f1.jpg',
          round: 2,
          preview_version: 9,
          model_ms: 900,
          tool_ms: 500,
        },
      },
    ];
    const job = makeJob({ events: processEvents });
    const { unmount } = render(<AgentPanel {...panelProps({ job })} />);
    const rows = document.querySelectorAll('.agent-process-step');
    expect(rows).toHaveLength(2);
    expect(rows[0].className).toContain('is-kind-locate');
    const locateItems = rows[0].querySelectorAll('.agent-locate-item');
    expect(locateItems).toHaveLength(2);
    expect(locateItems[0].classList.contains('is-top')).toBe(true);
    expect(locateItems[1].classList.contains('is-low')).toBe(true);
    const bars = rows[0].querySelectorAll<HTMLElement>('.agent-locate-bar > span');
    expect(bars).toHaveLength(2);
    expect(bars[0].style.width).toBe('92%');
    expect(bars[1].style.width).toBe('40%');
    const warningStrip = rows[0].querySelector('.agent-locate-warnings');
    expect(warningStrip?.textContent).toContain(locateWarning);
    expect(
      (warningStrip?.textContent ?? '').split(locateWarning).length - 1,
    ).toBe(1);
    expect(rows[0].querySelector('.agent-step-title')?.textContent).toBe(
      '定位 2 个候选（L1、L2）',
    );
    expect(rows[0].querySelector('.agent-step-kind')?.textContent).toBe('定位');
    const detail = rows[0].querySelector('.agent-step-detail');
    expect(detail?.textContent ?? '').not.toContain(locateWarning);
    expect(detail?.textContent ?? '').not.toContain('最高 score');
    expect(detail?.textContent ?? '').not.toContain('平均置信');
    const rowText = rows[0].textContent ?? '';
    expect(rowText.split(locateWarning).length - 1).toBe(1);
    expect(
      rows[0]
        .querySelector('.agent-process-step-btn')
        ?.getAttribute('title'),
    ).toContain(locateWarning);
    expect(rows[1].className).toContain('is-kind-observe');
    expect(rows[1].querySelector('.agent-step-title')?.textContent).toBe(
      '骨增强视图',
    );
    expect(rows[1].querySelector('.agent-step-kind')?.textContent).toBe('观察');
    const thumbs = document.querySelectorAll<HTMLImageElement>(
      '.agent-process-thumb',
    );
    expect(thumbs).toHaveLength(2);
    expect(thumbs[0].getAttribute('src')).toContain('v=8');
    expect(thumbs[1].getAttribute('src')).toContain('v=9');
    unmount();
  });

  it('labels non-step-limit partial jobs as 部分完成', () => {
    const base = makeJob();
    const job = makeJob({
      status: 'partial',
      step_limit_reached: false,
      result: {
        ...base.result,
        message: '已达到 token 预算上限，已停止继续调用模型',
      },
    });
    const { unmount } = render(<AgentPanel {...panelProps({ job })} />);
    expect(document.querySelector('.agent-status')?.textContent).toBe('部分完成');
    expect(document.querySelector('.agent-status')?.className).toContain(
      'is-partial',
    );
    unmount();
  });

});
