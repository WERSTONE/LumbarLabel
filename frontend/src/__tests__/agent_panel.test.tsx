import { afterEach, describe, expect, it, vi } from 'vitest';
import { AgentPanel } from '../components/AgentPanel';
import type { AgentConfig, AgentJobSnapshot } from '../api/types';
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
