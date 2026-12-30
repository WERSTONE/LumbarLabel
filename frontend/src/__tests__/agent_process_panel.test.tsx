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
