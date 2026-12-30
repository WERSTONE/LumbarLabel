import { act } from 'react';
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
    id: 'job_pause',
    subject: '0001',
    series: 'high',
    frame: 'f1.jpg',
    repeat: null,
    task: 'annotate_frame',
    vertebra: null,
    status: 'running',
    created_at: 1,
    started_at: 2,
    finished_at: null,
    step: 1,
    max_steps: 12,
    cancel_requested: false,
    paused: false,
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

describe('useAgent pause/resume', () => {
  it('pauses and resumes the active job and keeps polling while paused', async () => {
    vi.useFakeTimers();
    const calls: Array<{ url: string; method: string }> = [];
    let polls = 0;
    const fetchMock = vi.fn(async (url: string, init?: RequestInit) => {
      const method = init?.method ?? 'GET';
      calls.push({ url, method });
      if (url === '/api/agent/config') return mockResponse(config);
      if (url.startsWith('/api/agent/jobs?')) return mockResponse({ jobs: [] });
      if (url === '/api/agent/jobs' && method === 'POST') return mockResponse(makeJob());
      if (url === '/api/agent/jobs/job_pause/pause' && method === 'POST') {
        return mockResponse(makeJob({ paused: true }));
      }
      if (url === '/api/agent/jobs/job_pause/resume' && method === 'POST') {
        return mockResponse(makeJob({ paused: false }));
      }
      if (url.startsWith('/api/agent/jobs/job_pause?')) {
        polls += 1;
        return mockResponse(makeJob({ paused: false, step: 1 + polls }));
      }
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
      await vi.advanceTimersByTimeAsync(0);
    });
    await act(async () => {
      await agent.startJob({
        subject: '0001',
        series: 'high',
        frame: 'f1.jpg',
        task: 'annotate_frame',
      });
    });
    await act(async () => {
      await vi.advanceTimersByTimeAsync(700);
    });
    expect(agent.job?.paused).toBe(false);

    await act(async () => {
      await agent.pauseJob();
    });
    expect(calls).toContainEqual({
      url: '/api/agent/jobs/job_pause/pause',
      method: 'POST',
    });
    expect(agent.job?.paused).toBe(true);
    expect(agent.activeJob?.paused).toBe(true);

    const beforePolls = polls;
    await act(async () => {
      await vi.advanceTimersByTimeAsync(1300);
    });
    expect(polls).toBeGreaterThan(beforePolls);

    await act(async () => {
      await agent.resumeJob();
    });
    expect(calls).toContainEqual({
      url: '/api/agent/jobs/job_pause/resume',
      method: 'POST',
    });
    expect(agent.job?.paused).toBe(false);
    unmount();
  });
});
