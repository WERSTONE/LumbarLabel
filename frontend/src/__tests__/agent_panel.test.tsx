import { act } from 'react';
import { createRoot } from 'react-dom/client';
import { afterEach, describe, expect, it, vi } from 'vitest';
import { AgentPanel } from '../components/AgentPanel';
import {
  VERTEBRAE,
  type AgentConfig,
  type AgentJobSnapshot,
  type ContextResponse,
  type TemplateVariant,
} from '../api/types';
import { click, findButton, findButtonContaining, flush, render } from './test_utils';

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

function makeTemplate(level: string): TemplateVariant {
  return {
    vertebra: level,
    version: 1,
    source_image: 'high/R01.jpg',
    active: true,
    angle_deg: 0,
    sign: 1,
    area_px2: 100,
    linear_size_px: 10,
    centroid: [50, 50],
    contour: [
      [0, 0],
      [10, 0],
      [10, 10],
      [0, 10],
    ],
  };
}

function allTemplates(
  excluded: string[] = [],
): Record<string, TemplateVariant[]> {
  return Object.fromEntries(
    VERTEBRAE.filter((level) => !excluded.includes(level)).map((level) => [
      level,
      [makeTemplate(level)],
    ]),
  );
}

function makeContext(
  overrides: {
    vertebrae?: Record<string, Record<string, unknown>>;
    missing?: Record<string, Record<string, unknown>>;
    templates?: Record<string, TemplateVariant[]>;
  } = {},
): ContextResponse {
  return {
    subject: '0001',
    series: 'high',
    frame: 'f1.jpg',
    frame_index: 1,
    frame_count: 2,
    image_size: [100, 100],
    frame_status: 'none',
    unrecorded: [...VERTEBRAE],
    templates: overrides.templates ?? allTemplates(),
    frame_detail: {
      width: 100,
      height: 100,
      image: 'f1.jpg',
      frame_status: 'none',
      vertebrae: overrides.vertebrae ?? {},
      missing: overrides.missing ?? {},
    },
  } as unknown as ContextResponse;
}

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
    step: 12,
    max_steps: 12,
    step_limit_reached: true,
    cancel_requested: false,
    progress: 1,
    events: [],
    next_seq: 0,
    result: {
      drafts: [],
      missing: [],
      warnings: ['达到步骤上限', '达到步骤上限'],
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

describe('AgentPanel partial/recent/preflight states', () => {
  it('shows a single recent job, marks step-limit partial status, and dedupes warnings', () => {
    const { unmount } = render(<AgentPanel {...panelProps()} />);
    expect(document.body.textContent).toContain('最近运行');
    expect(document.body.textContent).toContain('达到步骤上限');
    expect(document.querySelectorAll('.agent-warning')).toHaveLength(1);
    expect(document.querySelector('.agent-status.is-partial')).not.toBeNull();
    unmount();
  });

  it('keeps poll retry visible', () => {
    const onRetryPoll = vi.fn();
    const { unmount } = render(
      <AgentPanel {...panelProps({ pollError: '无法刷新任务状态：网络断开', onRetryPoll })} />,
    );
    expect(document.body.textContent).toContain('无法刷新任务状态');
    click(findButton('重试刷新'));
    expect(onRetryPoll).toHaveBeenCalled();
    unmount();
  });

  it('shows preflight failure with retry and disables start', async () => {
    vi.stubGlobal(
      'fetch',
      vi.fn(async () => ({
        ok: false,
        status: 400,
        statusText: 'Bad Request',
        text: async () => JSON.stringify({ error: 'bad' }),
      }) as unknown as Response),
    );
    const { unmount } = render(
      <AgentPanel {...panelProps({ job: null, recentJobs: [] })} />,
    );
    const taskTrigger = document.querySelector<HTMLButtonElement>(
      'button[aria-label="AI 助手任务"]',
    );
    click(taskTrigger);
    const trackOption = Array.from(document.querySelectorAll<HTMLElement>('[role="option"]')).find(
      (element) => element.textContent?.includes('批量跟踪'),
    );
    click(trackOption ?? null);
    await flush();
    expect(document.body.textContent).toContain('预检失败');
    expect(findButton('重试预检')).not.toBeNull();
    const start = findButton('开始');
    expect(start?.disabled).toBe(true);
    unmount();
  });
  it('shows retry for failed jobs and invokes onRetryJob', () => {
    const job = makeJob({ status: 'failed', error: '请求失败' });
    const onRetryJob = vi.fn();
    const { unmount } = render(
      <AgentPanel {...panelProps({ job, recentJobs: [job], onRetryJob })} />,
    );
    const retry = findButton('重试任务');
    expect(retry).not.toBeNull();
    expect(retry?.disabled).toBe(false);
    expect(findButtonContaining('前往待复核队列')).toBeNull();
    click(retry);
    expect(onRetryJob).toHaveBeenCalledWith(job);
    unmount();
  });

  it('offers continue-remaining and review-queue actions for partial track runs', () => {
    const job = makeJob({
      status: 'partial',
      task: 'track_frames',
      frame_count: 2,
      target_frames: ['f1.jpg', 'f2.jpg'],
      result: {
        drafts: [{ vertebra: 'L3', frame: 'f1.jpg', series: 'high' }],
        missing: [{ vertebra: 'L4', frame: 'f2.jpg', reason: 'occluded' }],
        warnings: [],
        message: '',
        usage: { prompt_tokens: 0, completion_tokens: 0, total_tokens: 0 },
        history_recorded: true,
        history_label: '再次运行',
        frames: [],
      },
    });
    const onRetryJob = vi.fn();
    const onOpenReviewQueue = vi.fn();
    const { unmount } = render(
      <AgentPanel
        {...panelProps({
          job,
          recentJobs: [job],
          canUndoJob: true,
          onRetryJob,
          onOpenReviewQueue,
        })}
      />,
    );
    const retry = findButton('继续剩余帧');
    expect(retry).not.toBeNull();
    expect(retry?.getAttribute('title')).toContain('已完成帧会跳过');
    click(retry);
    expect(onRetryJob).toHaveBeenCalledWith(job);

    const review = findButton('前往待复核队列（2）');
    expect(review).not.toBeNull();
    click(review);
    expect(onOpenReviewQueue).toHaveBeenCalledTimes(1);
    expect(findButton('撤销本次运行')).not.toBeNull();
    unmount();
  });

  it('renders compact config error/disabled empty states with retry and settings actions', () => {
    const onRetryConfig = vi.fn();
    const onOpenSettings = vi.fn();
    const first = render(
      <AgentPanel
        {...panelProps({
          job: null,
          recentJobs: [],
          config: null,
          configError: '配置读取失败',
          onRetryConfig,
          onOpenSettings,
        })}
      />,
    );
    expect(document.querySelector('.agent-empty-text')?.textContent).toContain(
      '无法读取 AI 助手配置',
    );
    expect(document.querySelector('.agent-empty-text')?.getAttribute('title')).toBe('配置读取失败');
    expect(document.querySelector('.agent-empty-actions')).not.toBeNull();
    click(findButton('重试'));
    expect(onRetryConfig).toHaveBeenCalledTimes(1);
    click(findButton('配置 AI 助手'));
    expect(onOpenSettings).toHaveBeenCalledTimes(1);
    first.unmount();

    const disabled = render(
      <AgentPanel
        {...panelProps({
          job: null,
          recentJobs: [],
          config: { ...config, enabled: false, configured: false },
        })}
      />,
    );
    expect(document.querySelector('.agent-empty-text')?.textContent).toContain('AI 助手未启用');
    disabled.unmount();
  });

  it('shows log/result titles and state chips without dropping long text', () => {
    const job = makeJob({
      status: 'completed',
      events: [
        {
          seq: 1,
          kind: 'tool',
          name: 'inspect_frame',
          title: '检查当前帧的非常长的步骤标题用于截断',
          detail: '很长的步骤详情用于截断显示并保留 title',
          status: 'done',
          time: 1,
        },
      ],
      result: {
        drafts: [{ vertebra: 'L3', frame: 'f1.jpg', series: 'high', angle_deg: 4.2, lam: 1.05 }],
        missing: [{ vertebra: 'L4', frame: 'f1.jpg', reason: 'occluded' }],
        warnings: ['达到步骤上限'],
        message: '',
        usage: { prompt_tokens: 0, completion_tokens: 0, total_tokens: 0 },
        history_recorded: false,
        history_label: null,
      },
    });
    const { unmount } = render(<AgentPanel {...panelProps({ job, recentJobs: [] })} />);
    const steps = document.querySelector('.agent-steps');
    expect(steps).not.toBeNull();
    const title = document.querySelector('.agent-step-title');
    expect(title?.getAttribute('title')).toContain('检查当前帧的非常长的步骤标题');
    const detail = document.querySelector('.agent-step-detail');
    expect(detail?.getAttribute('title')).toContain('很长的步骤详情');
    expect(document.querySelector('.agent-result-state.is-draft')?.textContent).toBe('AI 草稿');
    expect(document.querySelector('.agent-result-state.is-missing')?.textContent).toBe('缺失');
    expect(document.querySelector('.agent-warning')?.getAttribute('title')).toBe('达到步骤上限');
    expect(document.querySelector('.agent-result-meta')?.textContent).toContain('+4.2°');
    unmount();
  });

  it('hides retry and review-queue actions while running and without callbacks', () => {
    const runningJob = makeJob({
      status: 'running',
      result: {
        drafts: [{ vertebra: 'L3', frame: 'f1.jpg', series: 'high' }],
        missing: [],
        warnings: [],
        message: '',
        usage: { prompt_tokens: 0, completion_tokens: 0, total_tokens: 0 },
        history_recorded: false,
        history_label: null,
      },
    });
    const first = render(
      <AgentPanel
        {...panelProps({
          job: runningJob,
          recentJobs: [],
          onRetryJob: vi.fn(),
          onOpenReviewQueue: vi.fn(),
        })}
      />,
    );
    expect(findButtonContaining('重试任务')).toBeNull();
    expect(findButtonContaining('继续剩余帧')).toBeNull();
    expect(findButtonContaining('前往待复核队列')).toBeNull();
    first.unmount();

    const failed = makeJob({
      status: 'failed',
      error: '请求失败',
      result: {
        drafts: [{ vertebra: 'L3', frame: 'f1.jpg', series: 'high' }],
        missing: [],
        warnings: [],
        message: '',
        usage: { prompt_tokens: 0, completion_tokens: 0, total_tokens: 0 },
        history_recorded: false,
        history_label: null,
      },
    });
    const second = render(
      <AgentPanel {...panelProps({ job: failed, recentJobs: [failed] })} />,
    );
    expect(findButtonContaining('重试任务')).toBeNull();
    expect(findButtonContaining('前往待复核队列')).toBeNull();
    second.unmount();
  });

});

describe('AgentPanel single-vertebra target selection', () => {
  it('uses clear task labels and starts with the selected non-default vertebra', () => {
    const onStart = vi.fn(async () => null);
    const { unmount } = render(
      <AgentPanel
        {...panelProps({
          vertebra: 'L3',
          context: makeContext(),
          onStart,
          job: null,
          recentJobs: [],
        })}
      />,
    );
    const taskTrigger = document.querySelector<HTMLButtonElement>(
      'button[aria-label="AI 助手任务"]',
    );
    click(taskTrigger);
    const optionLabels = Array.from(
      document.querySelectorAll<HTMLElement>('[role="option"]'),
    ).map((option) => option.textContent?.trim());
    expect(optionLabels.some((label) => label?.includes('标注单椎体'))).toBe(true);
    expect(optionLabels.some((label) => label?.includes('标注当前帧'))).toBe(true);
    expect(optionLabels.some((label) => label?.includes('批量跟踪后续帧'))).toBe(true);
    expect(optionLabels.some((label) => label?.includes('复核当前帧'))).toBe(true);
    expect(optionLabels.some((label) => label?.includes('只读检查定位'))).toBe(true);
    expect(optionLabels.some((label) => label?.includes('标注 L3'))).toBe(false);
    click(
      Array.from(document.querySelectorAll<HTMLElement>('[role="option"]')).find(
        (option) => option.textContent?.includes('标注单椎体'),
      ) ?? null,
    );

    const l3 = document.querySelector<HTMLButtonElement>(
      '.agent-target-btn[aria-label^="目标椎体 L3"]',
    );
    expect(l3?.getAttribute('aria-pressed')).toBe('true');
    expect(document.querySelector('.agent-target-status')?.textContent).toContain(
      '未标注',
    );
    expect(document.querySelector('.agent-target-status')?.textContent).toContain(
      '有模板',
    );

    const l1 = document.querySelector<HTMLButtonElement>(
      '.agent-target-btn[aria-label^="目标椎体 L1"]',
    );
    click(l1);
    expect(l1?.getAttribute('aria-pressed')).toBe('true');
    expect(l3?.getAttribute('aria-pressed')).toBe('false');
    expect(document.querySelector('.agent-target-follow')?.textContent).toContain(
      '手动选择',
    );

    click(findButton('开始'));
    expect(onStart).toHaveBeenCalledTimes(1);
    expect(onStart).toHaveBeenCalledWith(
      expect.objectContaining({
        subject: '0001',
        series: 'high',
        frame: 'f1.jpg',
        task: 'annotate_vertebra',
        vertebra: 'L1',
      }),
    );
    unmount();
  });

  it('follows the toolbar vertebra until the user manually picks a target', () => {
    const container = document.createElement('div');
    document.body.appendChild(container);
    const root = createRoot(container);
    const base = panelProps({
      vertebra: 'L3',
      context: makeContext(),
      job: null,
      recentJobs: [],
    });
    act(() => {
      root.render(<AgentPanel {...base} />);
    });
    const activeLabel = () =>
      document.querySelector('.agent-target-btn[aria-pressed="true"]')
        ?.textContent;

    expect(activeLabel()).toBe('L3');
    act(() => {
      root.render(<AgentPanel {...base} vertebra="L4" />);
    });
    expect(activeLabel()).toBe('L4');

    const l1 = document.querySelector<HTMLButtonElement>(
      '.agent-target-btn[aria-label^="目标椎体 L1"]',
    );
    click(l1);
    expect(activeLabel()).toBe('L1');
    act(() => {
      root.render(<AgentPanel {...base} vertebra="L5" />);
    });
    expect(activeLabel()).toBe('L1');
    expect(
      document.querySelector('.agent-target-btn[aria-label^="目标椎体 L5"]')
        ?.getAttribute('aria-pressed'),
    ).toBe('false');

    act(() => root.unmount());
    container.remove();
  });

  it('blocks confirmed, manual-draft and untemplated targets with readable reasons', () => {
    const context = makeContext({
      vertebrae: {
        L3: { review_state: 'confirmed', source: 'human' },
        L5: {
          review_state: 'draft',
          source: 'human',
          transform: { cx: 10, cy: 10, lam: 1, phi_deg: 0 },
        },
      },
      missing: {
        L2: { review_state: 'confirmed', source: 'human', reason: 'occluded' },
      },
      templates: allTemplates(['L4']),
    });
    const { unmount } = render(
      <AgentPanel
        {...panelProps({
          vertebra: 'L3',
          context,
          job: null,
          recentJobs: [],
        })}
      />,
    );
    const start = findButton('开始');
    expect(start?.disabled).toBe(true);
    expect(start?.getAttribute('title')).toContain('已确认');
    const status = document.querySelector('.agent-target-status');
    expect(status?.textContent).toContain('已确认');
    expect(status?.textContent).toContain('请改选其他椎体');
    expect(
      document.querySelector('.agent-target-btn[aria-label^="目标椎体 L3"]')
        ?.getAttribute('title'),
    ).toContain('已确认');
    expect(
      document.querySelector('.agent-target-btn[aria-label^="目标椎体 L3"]')
        ?.classList.contains('is-blocked'),
    ).toBe(true);

    click(
      document.querySelector('.agent-target-btn[aria-label^="目标椎体 L5"]'),
    );
    expect(findButton('开始')?.disabled).toBe(true);
    expect(findButton('开始')?.getAttribute('title')).toContain('人工草稿');
    expect(document.querySelector('.agent-target-status')?.textContent).toContain(
      '人工草稿',
    );

    click(
      document.querySelector('.agent-target-btn[aria-label^="目标椎体 L4"]'),
    );
    expect(findButton('开始')?.disabled).toBe(true);
    expect(findButton('开始')?.getAttribute('title')).toContain('无模板');
    expect(document.querySelector('.agent-target-status')?.textContent).toContain(
      '无模板',
    );

    click(
      document.querySelector('.agent-target-btn[aria-label^="目标椎体 L1"]'),
    );
    expect(findButton('开始')?.disabled).toBe(false);
    unmount();
  });

  it('allows AI drafts and AI missing drafts to be regenerated', () => {
    const context = makeContext({
      vertebrae: {
        L3: { review_state: 'draft', source: 'llm:test' },
      },
      missing: {
        L2: { review_state: 'draft', source: 'llm:test', reason: 'occluded' },
      },
    });
    const { unmount } = render(
      <AgentPanel
        {...panelProps({
          vertebra: 'L3',
          context,
          job: null,
          recentJobs: [],
        })}
      />,
    );
    expect(document.querySelector('.agent-target-status')?.textContent).toContain(
      'AI 草稿',
    );
    expect(findButton('开始')?.disabled).toBe(false);

    click(
      document.querySelector('.agent-target-btn[aria-label^="目标椎体 L2"]'),
    );
    expect(document.querySelector('.agent-target-status')?.textContent).toContain(
      '缺失 · AI 草稿',
    );
    expect(findButton('开始')?.disabled).toBe(false);
    unmount();
  });

  it('hides primary annotation state in blind repeat mode but keeps targets selectable', () => {
    const onStart = vi.fn(async () => null);
    const context = makeContext({
      vertebrae: { L3: { review_state: 'confirmed', source: 'human' } },
    });
    const { unmount } = render(
      <AgentPanel
        {...panelProps({
          vertebra: 'L3',
          repeat: 'R2',
          context,
          onStart,
          job: null,
          recentJobs: [],
        })}
      />,
    );
    const status = document.querySelector('.agent-target-status');
    expect(status?.textContent).toContain('盲标副本');
    expect(status?.textContent).not.toContain('已确认');
    expect(status?.textContent).toContain('仅作用于当前盲标副本');
    expect(document.querySelectorAll('.agent-target-btn.is-blocked')).toHaveLength(0);
    expect(findButton('开始')?.disabled).toBe(false);

    click(
      document.querySelector('.agent-target-btn[aria-label^="目标椎体 L1"]'),
    );
    click(findButton('开始'));
    expect(onStart).toHaveBeenCalledWith(
      expect.objectContaining({
        task: 'annotate_vertebra',
        vertebra: 'L1',
        repeat: 'R2',
      }),
    );
    unmount();
  });

  it('handles missing or stale context gracefully while keeping the target runnable', () => {
    const onStart = vi.fn(async () => null);
    const stale = makeContext();
    const { unmount } = render(
      <AgentPanel
        {...panelProps({
          vertebra: 'L3',
          context: { ...stale, frame: 'f2.jpg' },
          onStart,
          job: null,
          recentJobs: [],
        })}
      />,
    );
    const status = document.querySelector('.agent-target-status');
    expect(status?.textContent).toContain('未知');
    expect(status?.textContent).toContain('上下文未载入');
    expect(findButton('开始')?.disabled).toBe(false);
    click(findButton('开始'));
    expect(onStart).toHaveBeenCalledWith(
      expect.objectContaining({ task: 'annotate_vertebra', vertebra: 'L3' }),
    );
    unmount();
  });
});

describe('AgentPanel all-recorded and undo feedback', () => {
  it('reports no eligible target when every vertebra is recorded', () => {
    const vertebrae = Object.fromEntries(
      VERTEBRAE.map((level) => [
        level,
        { source: 'manual', review_state: 'confirmed' },
      ]),
    );
    const { unmount } = render(
      <AgentPanel
        {...panelProps({
          job: null,
          recentJobs: [],
          context: makeContext({ vertebrae }),
        })}
      />,
    );
    const start = findButton('开始') as HTMLButtonElement;
    expect(start.disabled).toBe(true);
    expect(start.title).toContain('本帧全部椎体已有记录或不可用');
    expect(
      document.querySelector('.agent-target-status')?.textContent,
    ).toContain('无可标注目标');
    const targets = Array.from(
      document.querySelectorAll<HTMLButtonElement>('.agent-target-btn'),
    );
    expect(targets.every((btn) => btn.getAttribute('aria-disabled') === 'true')).toBe(
      true,
    );
    unmount();
  });

  it('describes read-only review and blocks an all-recorded frame run', () => {
    const vertebrae = Object.fromEntries(
      VERTEBRAE.map((level) => [
        level,
        { source: 'manual', review_state: 'confirmed' },
      ]),
    );
    const { unmount } = render(
      <AgentPanel
        {...panelProps({
          job: null,
          recentJobs: [],
          context: makeContext({ vertebrae }),
        })}
      />,
    );
    const taskTrigger = document.querySelector<HTMLButtonElement>(
      'button[aria-label="AI 助手任务"]',
    );
    click(taskTrigger);
    click(
      Array.from(document.querySelectorAll<HTMLElement>('[role="option"]')).find(
        (option) => option.textContent?.includes('复核当前帧'),
      ) ?? null,
    );
    expect((findButton('开始') as HTMLButtonElement).title).toBe(
      '开始 AI 复核（只读，不保存草稿）',
    );

    click(taskTrigger);
    click(
      Array.from(document.querySelectorAll<HTMLElement>('[role="option"]')).find(
        (option) => option.textContent?.includes('标注当前帧'),
      ) ?? null,
    );
    const start = findButton('开始') as HTMLButtonElement;
    expect(start.disabled).toBe(true);
    expect(document.querySelector('.agent-task-block-note')?.textContent).toContain(
      '无待标注节段',
    );
    unmount();
  });

  it('marks the active job as undone and hides stale result counts/actions', () => {
    const job = makeJob({
      task: 'annotate_frame',
      result: {
        drafts: [
          {
            vertebra: 'L2',
            frame: 'f1.jpg',
            series: 'high',
            angle_deg: 2,
            lam: 0.34,
          },
        ],
        missing: [],
        warnings: [],
        message: '已保存 L2 草稿',
        usage: { prompt_tokens: 0, completion_tokens: 0, total_tokens: 0 },
        history_recorded: true,
        history_label: 'Agent：L2 草稿',
      },
    });
    const { unmount } = render(
      <AgentPanel
        {...panelProps({
          context: makeContext(),
          job,
          recentJobs: [job],
          canUndoJob: true,
          undoneJobId: job.id,
        })}
      />,
    );
    expect(document.querySelector('.agent-undone-note')?.textContent).toContain(
      '已撤销',
    );
    expect(document.querySelector('.agent-counts')).toBeNull();
    expect(document.querySelector('.agent-results')).toBeNull();
    expect(document.querySelector('.agent-undo-btn')).toBeNull();
    expect(document.querySelector('.agent-review-btn')).toBeNull();
    unmount();
  });
});

describe('AgentPanel adjust_annotation job display', () => {
  it('shows adjust target, instruction summary and result rows for adjust jobs', () => {
    const job = makeJob({
      id: 'job_adjust',
      task: 'adjust_annotation',
      vertebra: 'L3',
      instruction: '向上移动一点并顺时针微调',
      status: 'completed',
      result: {
        drafts: [
          {
            vertebra: 'L3',
            frame: 'f1.jpg',
            series: 'high',
            angle_deg: 5,
            lam: 0.32,
          },
        ],
        missing: [],
        warnings: [],
        message: '',
        usage: { prompt_tokens: 0, completion_tokens: 0, total_tokens: 0 },
        history_recorded: false,
        history_label: null,
      },
    });
    const { unmount } = render(
      <AgentPanel
        {...panelProps({
          job,
          recentJobs: [job],
        })}
      />,
    );
    const text = document.body.textContent ?? '';
    expect(text).toContain('调整 L3');
    expect(document.querySelector('.agent-job-target')?.textContent).toContain(
      '调整 L3',
    );
    expect(document.querySelector('.agent-instruction')?.textContent).toContain(
      '调整说明',
    );
    expect(document.querySelector('.agent-instruction-text')?.textContent).toBe(
      '向上移动一点并顺时针微调',
    );
    expect(document.querySelector('.agent-instruction')?.getAttribute('title')).toBe(
      '向上移动一点并顺时针微调',
    );
    expect(text).toContain('AI 草稿');
    expect(document.querySelector('.agent-results')).not.toBeNull();
    expect(document.querySelector('.agent-recent-title')?.textContent).toContain(
      '调整 L3',
    );
    unmount();
  });
});
