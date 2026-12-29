import { afterEach, describe, expect, it, vi } from 'vitest';
import { AgentPanel } from './components/AgentPanel';
import type { AgentConfig, AgentJobSnapshot } from './api/types';
import { click, findButton, flush, render } from './test_utils';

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
});
