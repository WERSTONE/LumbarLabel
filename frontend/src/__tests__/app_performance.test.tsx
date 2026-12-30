import { act } from 'react';
import { createRoot } from 'react-dom/client';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import type {
  AgentConfig,
  McpConfigResponse,
  SeriesInfo,
  SubjectSummary,
} from '../api/types';
import { initializeApiConfig } from '../api/client';
import { AppDialogs } from '../components/AppDialogs';
import { ErrorBoundary } from '../components/ErrorBoundary';
import type { AgentState } from '../hooks/useAgent';
import type { AppState } from '../hooks/useAppState';
import {
  preloadDeferredChunks,
  preloadSettingsDialog,
  scheduleIdlePreload,
} from '../lib/dialogPreload';
import { click, flush, render } from './test_utils';

async function waitFor(check: () => boolean, timeoutMs = 2000): Promise<void> {
  const deadline = Date.now() + timeoutMs;
  while (Date.now() < deadline) {
    if (check()) return;
    await act(async () => {
      await new Promise((resolve) => window.setTimeout(resolve, 10));
    });
  }
}

vi.mock('@tauri-apps/api/core', () => ({ invoke: vi.fn() }));

function mockResponse(body: unknown, status = 200) {
  return {
    ok: status >= 200 && status < 300,
    status,
    statusText: status >= 400 ? 'Error' : 'OK',
    text: async () => JSON.stringify(body),
  } as unknown as Response;
}

function requestUrl(input: RequestInfo | URL): string {
  return typeof input === 'string' ? input : input instanceof URL ? input.href : input.url;
}

const baseConfig: AgentConfig = {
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

function mcpResponse(): McpConfigResponse {
  return {
    client: 'claude',
    client_label: 'Claude Desktop',
    command: 'C:/Program Files/LumbarLabel/lumbarlabel-mcp.exe',
    args: ['--stdio'],
    env: {
      LUMBARLABEL_DATA: 'D:/data',
      LUMBARLABEL_API_TOKEN: 'secret-token',
    },
    config: { mcpServers: { lumbarlabel: { command: 'x' } } },
    config_json: '{"mcpServers":{}}',
    config_paths: ['C:/Users/me/AppData/Roaming/Claude/claude_desktop_config.json'],
    mode: 'bundled',
    packaged_available: true,
    warnings: [],
  };
}

function installFetch() {
  const fetchMock = vi.fn(async (input: RequestInfo | URL) => {
    const url = new URL(requestUrl(input), 'http://localhost');
    if (url.pathname === '/api/health') {
      return mockResponse({ ok: true, version: '9.9', data_root: 'D:/data' });
    }
    if (url.pathname === '/api/settings/scan') {
      return mockResponse({
        path: url.searchParams.get('path') ?? 'D:/data',
        exists: true,
        is_dir: true,
        readable: true,
        writable: true,
        subject_count: 1,
        series_count: 1,
        total_images: 1,
        subjects: [],
        error: null,
      });
    }
    if (url.pathname === '/api/mcp/config') {
      return mockResponse(mcpResponse());
    }
    return mockResponse({});
  });
  vi.stubGlobal('fetch', fetchMock);
  return fetchMock;
}

function makeState(): AppState {
  const subjects: SubjectSummary[] = [{ name: '0001', path: '', series: [], total_images: 1 }];
  const seriesList: SeriesInfo[] = [{ name: 'high', count: 1 }];
  return {
    dataRoot: 'D:/data',
    subject: '0001',
    series: 'high',
    frame: 'f1.jpg',
    subjects,
    seriesList,
    context: null,
    activeRepeat: null,
    repeatIds: [],
    branches: [],
    frames: [],
  } as unknown as AppState;
}

function makeAgent(): AgentState {
  return {
    config: baseConfig,
    configLoading: false,
    configError: null,
    loadConfig: vi.fn(),
    saveConfig: vi.fn(async () => baseConfig),
    testConnection: vi.fn(async () => ({ ok: true, message: 'ok' })),
    testCapabilities: vi.fn(async () => ({
      ok: true,
      tool_calling: true,
      vision: true,
    })),
  } as unknown as AgentState;
}

function renderDialogs(dialog: Parameters<typeof AppDialogs>[0]['dialog'], setDialog: ReturnType<typeof vi.fn>) {
  const container = document.createElement('div');
  document.body.appendChild(container);
  const root = createRoot(container);
  const state = makeState();
  const renderWith = (nextDialog: Parameters<typeof AppDialogs>[0]['dialog']) => {
    act(() => {
      root.render(
        <AppDialogs
          dialog={nextDialog}
          setDialog={setDialog as never}
          state={state}
          stateRef={{ current: state }}
          agent={makeAgent()}
          onReviewJump={vi.fn()}
          onReviewChanged={vi.fn()}
          onReviewNotify={vi.fn()}
        />,
      );
    });
  };
  renderWith(dialog);
  return {
    root,
    renderWith,
    unmount: () => {
      act(() => root.unmount());
      container.remove();
    },
  };
}

beforeEach(async () => {
  delete (window as unknown as Record<string, unknown>).__TAURI_INTERNALS__;
  delete (window as unknown as Record<string, unknown>).__TAURI__;
  await initializeApiConfig();
});

afterEach(() => {
  vi.unstubAllGlobals();
  vi.restoreAllMocks();
  vi.useRealTimers();
  document.body.innerHTML = '';
});

describe('ErrorBoundary', () => {
  it('renders a concise recovery screen without exposing the error stack', () => {
    const errorSpy = vi.spyOn(console, 'error').mockImplementation(() => undefined);
    function Broken(): never {
      throw new Error('boom-secret-stack');
    }
    const { unmount } = render(
      <ErrorBoundary>
        <Broken />
      </ErrorBoundary>,
    );
    expect(document.querySelector('.empty-card')).not.toBeNull();
    expect(document.body.textContent).toContain('界面遇到异常');
    expect(document.body.textContent).toContain('重新载入');
    expect(document.body.textContent).not.toContain('boom-secret-stack');
    expect(document.querySelector('.empty-actions .btn-primary')).not.toBeNull();
    expect(errorSpy).toHaveBeenCalledWith(
      'LumbarLabel render error',
      expect.any(Error),
      expect.anything(),
    );
    unmount();
  });

  it('renders children normally when nothing throws', () => {
    const errorSpy = vi.spyOn(console, 'error').mockImplementation(() => undefined);
    const { container, unmount } = render(
      <ErrorBoundary>
        <div className="healthy-child">正常内容</div>
      </ErrorBoundary>,
    );
    expect(container.querySelector('.healthy-child')?.textContent).toBe('正常内容');
    expect(document.querySelector('.empty-card')).toBeNull();
    expect(errorSpy).not.toHaveBeenCalled();
    unmount();
  });
});

describe('Dialog lazy loading and nested modal stack', () => {
  it('loads Settings on demand and keeps it mounted under MCP when returning to Settings', async () => {
    installFetch();
    const setDialog = vi.fn();
    const dialogs = renderDialogs({ type: 'settings' }, setDialog);
    await waitFor(() => document.querySelectorAll('.modal-title').length === 1);
    await flush(3);
    expect(Array.from(document.querySelectorAll('.modal-title')).map((node) => node.textContent))
      .toEqual(['设置']);

    dialogs.renderWith({ type: 'mcpConfig', returnTo: 'settings' });
    await waitFor(() => document.querySelectorAll('.modal-title').length === 2);
    await flush(3);
    const titles = Array.from(document.querySelectorAll('.modal-title')).map(
      (node) => node.textContent,
    );
    expect(titles).toEqual(['设置', 'MCP 配置向导']);
    const backdrops = Array.from(document.querySelectorAll('.modal-backdrop'));
    expect(backdrops).toHaveLength(2);
    expect(backdrops[0].hasAttribute('inert')).toBe(true);
    expect(backdrops[1].hasAttribute('inert')).toBe(false);

    const closeButtons = document.querySelectorAll<HTMLButtonElement>('.modal-close');
    click(closeButtons[closeButtons.length - 1]);
    expect(setDialog).toHaveBeenCalledWith({ type: 'settings' });
    dialogs.unmount();
  });

  it('renders lazy History dialog after resolving its chunk', async () => {
    installFetch();
    const setDialog = vi.fn();
    const dialogs = renderDialogs({ type: 'history' }, setDialog);
    await waitFor(
      () => document.querySelector('.modal-title')?.textContent === '操作历史 · 0001',
    );
    await flush(2);
    expect(document.querySelector('.modal-title')?.textContent).toBe('操作历史 · 0001');
    dialogs.unmount();
  });
});

describe('Idle preload scheduling', () => {
  it('uses requestIdleCallback when available and cancels on cleanup', () => {
    const requestIdleCallback = vi.fn(
      (_callback: () => void, _options?: { timeout?: number }) => 77,
    );
    const cancelIdleCallback = vi.fn();
    Object.defineProperty(window, 'requestIdleCallback', {
      configurable: true,
      value: requestIdleCallback,
    });
    Object.defineProperty(window, 'cancelIdleCallback', {
      configurable: true,
      value: cancelIdleCallback,
    });
    try {
      const cancel = scheduleIdlePreload();
      expect(requestIdleCallback).toHaveBeenCalledTimes(1);
      expect(requestIdleCallback.mock.calls[0][0]).toBeTypeOf('function');
      expect(requestIdleCallback.mock.calls[0][1]).toEqual({ timeout: 2000 });
      cancel();
      expect(cancelIdleCallback).toHaveBeenCalledWith(77);
    } finally {
      delete (window as unknown as Record<string, unknown>).requestIdleCallback;
      delete (window as unknown as Record<string, unknown>).cancelIdleCallback;
    }
  });

  it('falls back to a cancellable timeout without throwing in jsdom', () => {
    vi.useFakeTimers();
    const cancel = scheduleIdlePreload();
    expect(() => cancel()).not.toThrow();
    expect(() => vi.runOnlyPendingTimers()).not.toThrow();
  });

  it('deduplicates preload requests and never rejects', async () => {
    const first = preloadSettingsDialog();
    const second = preloadSettingsDialog();
    expect(first).toBe(second);
    await expect(first).resolves.toBeDefined();
    await expect(preloadDeferredChunks()).resolves.toHaveLength(12);
  });
});
