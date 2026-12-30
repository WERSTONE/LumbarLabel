import { act, useState } from 'react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { initializeApiConfig } from '../api/client';
import { useAgent } from '../hooks/useAgent';
import type { AgentConfig, AgentJobSnapshot } from '../api/types';
import { render } from './test_utils';

vi.mock('@tauri-apps/api/core', () => ({ invoke: vi.fn() }));

function mockResponse(body: unknown, status = 200) {
  return {
    ok: status >= 200 && status < 300,
    status,
    statusText: status >= 400 ? 'Error' : 'OK',
    text: async () => JSON.stringify(body),
  } as unknown as Response;
}

const config: AgentConfig = {
  enabled: true,
  configured: true,
  provider: 'openai',
  base_url: 'https://api.openai.com/v1',
  model: 'gpt-4.1-mini',
  has_api_key: false,
  key_source: 'none',
  max_steps: 12,
  timeout_s: 60,
};

function makeJob(overrides: Partial<AgentJobSnapshot> = {}): AgentJobSnapshot {
  return {
    id: 'job_1',
    subject: '0001',
    series: 'high',
    frame: 'f1.jpg',
    repeat: 'R1',
    task: 'annotate_vertebra',
    vertebra: 'L3',
    status: 'running',
    created_at: 1,
    started_at: 2,
    finished_at: null,
    step: 1,
    max_steps: 12,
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

beforeEach(async () => {
  delete (window as unknown as Record<string, unknown>).__TAURI_INTERNALS__;
  delete (window as unknown as Record<string, unknown>).__TAURI__;
  await initializeApiConfig();
});

afterEach(() => {
  vi.useRealTimers();
  vi.unstubAllGlobals();
  document.body.innerHTML = '';
});

describe('useAgent polling failure recovery', () => {
  it('keeps the job id, shows pollError, and still allows stopping after repeated poll failures', async () => {
    vi.useFakeTimers();
    const calls: Array<{ url: string; method: string }> = [];
    const fetchMock = vi.fn(async (url: string, init?: RequestInit) => {
      const method = init?.method ?? 'GET';
      calls.push({ url, method });
      if (url === '/api/agent/config') return mockResponse(config);
      if (url.startsWith('/api/agent/jobs?')) return mockResponse({ jobs: [] });
      if (url === '/api/agent/jobs' && method === 'POST') return mockResponse(makeJob());
      if (url.includes('/cancel')) {
        return mockResponse(makeJob({ status: 'cancelled', cancel_requested: true }));
      }
      if (url.startsWith('/api/agent/jobs/job_1?')) {
        throw new TypeError('poll failed');
      }
      return mockResponse({ ok: true });
    });
    vi.stubGlobal('fetch', fetchMock);

    let agent!: ReturnType<typeof useAgent>;
    function Harness() {
      agent = useAgent({ subject: '0001', repeat: 'R1' });
      return null;
    }
    const { unmount } = render(<Harness />);
    await act(async () => {
      await vi.advanceTimersByTimeAsync(0);
    });
    await act(async () => {
      await agent.startJob({
        subject: '0001',
        series: 'high',
        frame: 'f1.jpg',
        task: 'annotate_vertebra',
        vertebra: 'L3',
        repeat: 'R1',
      });
    });
    expect(agent.job?.id).toBe('job_1');

    await act(async () => {
      await vi.advanceTimersByTimeAsync(6000);
    });
    expect(agent.pollError).toContain('无法刷新任务状态');
    expect(agent.job?.id).toBe('job_1');

    await act(async () => {
      await agent.cancelJob();
    });
    expect(calls.some((call) => call.url === '/api/agent/jobs/job_1/cancel')).toBe(true);
    expect(agent.job?.status).toBe('cancelled');
    unmount();
  });

  it('recovers polling through retryPoll', async () => {
    vi.useFakeTimers();
    let pollFailures = 0;
    const fetchMock = vi.fn(async (url: string, init?: RequestInit) => {
      const method = init?.method ?? 'GET';
      if (url === '/api/agent/config') return mockResponse(config);
      if (url.startsWith('/api/agent/jobs?')) return mockResponse({ jobs: [makeJob()] });
      if (url === '/api/agent/jobs' && method === 'POST') return mockResponse(makeJob());
      if (url.startsWith('/api/agent/jobs/job_1?')) {
        if (pollFailures < 4) {
          pollFailures += 1;
          throw new TypeError('poll failed');
        }
        return mockResponse(
          makeJob({
            status: 'completed',
            result: {
              drafts: [],
              missing: [],
              warnings: ['达到步骤上限'],
              message: '',
              usage: { prompt_tokens: 0, completion_tokens: 0, total_tokens: 0 },
              history_recorded: false,
              history_label: null,
            },
          }),
        );
      }
      return mockResponse({ ok: true });
    });
    vi.stubGlobal('fetch', fetchMock);

    let agent!: ReturnType<typeof useAgent>;
    function Harness() {
      agent = useAgent({ subject: '0001', repeat: 'R1' });
      return null;
    }
    const { unmount } = render(<Harness />);
    await act(async () => {
      await vi.advanceTimersByTimeAsync(0);
    });
    await act(async () => {
      await vi.advanceTimersByTimeAsync(6000);
    });
    expect(agent.pollError).toContain('无法刷新任务状态');

    act(() => {
      agent.retryPoll();
    });
    await act(async () => {
      await vi.advanceTimersByTimeAsync(1000);
    });
    expect(agent.pollError).toBeNull();
    expect(agent.job?.status).toBe('completed');
    unmount();
  });

  it('keeps a just-started job visible as activeJob when scope changes during start', async () => {
    const calls: Array<{ url: string; method: string }> = [];
    let resolveCreate: (response: Response) => void = () => undefined;
    const createPromise = new Promise<Response>((resolve) => {
      resolveCreate = resolve;
    });
    const job = makeJob();
    const fetchMock = vi.fn(async (url: string, init?: RequestInit) => {
      const method = init?.method ?? 'GET';
      calls.push({ url, method });
      if (url === '/api/agent/config') return mockResponse(config);
      if (url.startsWith('/api/agent/jobs?')) return mockResponse({ jobs: [] });
      if (url === '/api/agent/jobs' && method === 'POST') return createPromise;
      if (url.includes('/cancel')) {
        return mockResponse(makeJob({ status: 'cancelled', cancel_requested: true }));
      }
      return mockResponse({ ok: true });
    });
    vi.stubGlobal('fetch', fetchMock);

    let agent!: ReturnType<typeof useAgent>;
    let setScope!: (value: { subject: string; repeat: string }) => void;
    function Harness() {
      const [scope, updateScope] = useState({ subject: '0001', repeat: 'R1' });
      setScope = updateScope;
      agent = useAgent({ subject: scope.subject, repeat: scope.repeat });
      return null;
    }
    const { unmount } = render(<Harness />);
    await act(async () => {
      await new Promise((resolve) => window.setTimeout(resolve, 0));
    });
    let startPromise!: Promise<string | null>;
    await act(async () => {
      startPromise = agent.startJob({
        subject: '0001',
        series: 'high',
        frame: 'f1.jpg',
        task: 'annotate_vertebra',
        vertebra: 'L3',
        repeat: 'R1',
      });
      await Promise.resolve();
    });
    act(() => {
      setScope({ subject: '0002', repeat: 'R9' });
    });
    await act(async () => {
      resolveCreate(mockResponse(job));
      await startPromise;
    });
    expect(agent.job).toBeNull();
    expect(agent.activeJob?.id).toBe('job_1');
    await act(async () => {
      await agent.cancelJob();
    });
    expect(calls.some((call) => call.url === '/api/agent/jobs/job_1/cancel')).toBe(true);
    expect(agent.activeJob).toBeNull();
    unmount();
  });

  it('refreshes has_api_key from config after saving', async () => {
    let configGets = 0;
    const fetchMock = vi.fn(async (url: string, init?: RequestInit) => {
      const method = init?.method ?? 'GET';
      if (url === '/api/agent/config' && method === 'GET') {
        configGets += 1;
        return mockResponse(
          configGets >= 2 ? { ...config, has_api_key: true, key_source: 'file' } : config,
        );
      }
      if (url === '/api/agent/config' && method === 'POST') {
        return mockResponse({ ...config, has_api_key: false });
      }
      if (url.startsWith('/api/agent/jobs?')) return mockResponse({ jobs: [] });
      return mockResponse({ ok: true });
    });
    vi.stubGlobal('fetch', fetchMock);

    let agent!: ReturnType<typeof useAgent>;
    function Harness() {
      agent = useAgent({ subject: '0001' });
      return null;
    }
    const { unmount } = render(<Harness />);
    await act(async () => {
      await new Promise((resolve) => window.setTimeout(resolve, 0));
    });
    let saved: AgentConfig | undefined;
    await act(async () => {
      saved = await agent.saveConfig({ api_key: 'sk-new' });
    });
    expect(saved?.has_api_key).toBe(true);
    expect(agent.config?.has_api_key).toBe(true);
    expect(configGets).toBeGreaterThanOrEqual(2);
    unmount();
  });
describe('useAgent retryJob', () => {
  it('retries a job, adopts the new snapshot, and reports the retry URL', async () => {
    const calls: Array<{ url: string; method: string }> = [];
    const retried = makeJob({ id: 'job_2', status: 'running', created_at: 4 });
    const fetchMock = vi.fn(async (url: string, init?: RequestInit) => {
      const method = init?.method ?? 'GET';
      calls.push({ url, method });
      if (url === '/api/agent/config') return mockResponse(config);
      if (url.startsWith('/api/agent/jobs?')) return mockResponse({ jobs: [] });
      if (url === '/api/agent/jobs/job_1/retry' && method === 'POST') {
        return mockResponse(retried);
      }
      return mockResponse({ ok: true });
    });
    vi.stubGlobal('fetch', fetchMock);

    let agent!: ReturnType<typeof useAgent>;
    function Harness() {
      agent = useAgent({ subject: '0001', repeat: 'R1' });
      return null;
    }
    const { unmount } = render(<Harness />);
    await act(async () => {
      await new Promise((resolve) => window.setTimeout(resolve, 0));
    });
    let result: string | null = 'unset';
    await act(async () => {
      result = await agent.retryJob('job_1');
    });
    expect(result).toBeNull();
    expect(calls).toContainEqual({ url: '/api/agent/jobs/job_1/retry', method: 'POST' });
    expect(agent.activeJob?.id).toBe('job_2');
    expect(agent.job?.id).toBe('job_2');
    expect(agent.startError).toBeNull();
    unmount();
  });

  it('sets startError when retry fails without replacing the active job', async () => {
    const fetchMock = vi.fn(async (url: string, init?: RequestInit) => {
      const method = init?.method ?? 'GET';
      if (url === '/api/agent/config') return mockResponse(config);
      if (url.startsWith('/api/agent/jobs?')) return mockResponse({ jobs: [] });
      if (url === '/api/agent/jobs/job_1/retry' && method === 'POST') {
        return mockResponse({ error: '任务不存在' }, 404);
      }
      return mockResponse({ ok: true });
    });
    vi.stubGlobal('fetch', fetchMock);

    let agent!: ReturnType<typeof useAgent>;
    function Harness() {
      agent = useAgent({ subject: '0001', repeat: 'R1' });
      return null;
    }
    const { unmount } = render(<Harness />);
    await act(async () => {
      await new Promise((resolve) => window.setTimeout(resolve, 0));
    });
    let result: string | null = null;
    await act(async () => {
      result = await agent.retryJob('job_1');
    });
    expect(result).toContain('任务不存在');
    expect(agent.startError).toContain('任务不存在');
    expect(agent.activeJob).toBeNull();
    expect(agent.job).toBeNull();
    unmount();
  });

  it('refuses to retry while another job is active', async () => {
    vi.useFakeTimers();
    const calls: string[] = [];
    const fetchMock = vi.fn(async (url: string, init?: RequestInit) => {
      const method = init?.method ?? 'GET';
      calls.push(`${method} ${url}`);
      if (url === '/api/agent/config') return mockResponse(config);
      if (url.startsWith('/api/agent/jobs?')) return mockResponse({ jobs: [makeJob()] });
      return mockResponse({ ok: true });
    });
    vi.stubGlobal('fetch', fetchMock);

    let agent!: ReturnType<typeof useAgent>;
    function Harness() {
      agent = useAgent({ subject: '0001', repeat: 'R1' });
      return null;
    }
    const { unmount } = render(<Harness />);
    await act(async () => {
      await vi.advanceTimersByTimeAsync(0);
    });
    expect(agent.activeJob?.id).toBe('job_1');
    let result: string | null = null;
    await act(async () => {
      result = await agent.retryJob('job_1');
    });
    expect(result).toBe('已有 AI 助手任务正在运行');
    expect(agent.startError).toBe('已有 AI 助手任务正在运行');
    expect(calls.some((call) => call.includes('/retry'))).toBe(false);
    unmount();
  });
});

});
