import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { initializeApiConfig } from '../api/client';
import type { AgentConfig, DataRootScanResponse } from '../api/types';
import { DataRootOnboarding } from '../components/DataRootOnboarding';
import { SettingsDialog } from '../components/SettingsDialog';
import {
  mergeRecentDataRoot,
  readRecentDataRoots,
  RECENT_DATA_ROOTS_KEY,
} from '../dataRootOnboarding';
import {
  click,
  findButton,
  findButtonContaining,
  flush,
  render,
} from './test_utils';

vi.mock('@tauri-apps/api/core', () => ({ invoke: vi.fn() }));

function mockResponse(body: unknown, status = 200) {
  return {
    ok: status >= 200 && status < 300,
    status,
    statusText: status >= 400 ? 'Error' : 'OK',
    text: async () => JSON.stringify(body),
  } as unknown as Response;
}

function scan(overrides: Partial<DataRootScanResponse> = {}): DataRootScanResponse {
  return {
    path: 'D:/data',
    exists: true,
    is_dir: true,
    readable: true,
    writable: true,
    subject_count: 2,
    series_count: 3,
    total_images: 10,
    subjects: [],
    error: null,
    ...overrides,
  };
}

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

function requestUrl(input: RequestInfo | URL): string {
  return typeof input === 'string' ? input : input instanceof URL ? input.href : input.url;
}

beforeEach(async () => {
  delete (window as unknown as Record<string, unknown>).__TAURI_INTERNALS__;
  delete (window as unknown as Record<string, unknown>).__TAURI__;
  window.localStorage.clear();
  await initializeApiConfig();
});

afterEach(() => {
  vi.unstubAllGlobals();
  window.localStorage.clear();
  document.body.innerHTML = '';
});

describe('recent data root storage', () => {
  it('stores at most five unique roots and reads them defensively', () => {
    window.localStorage.setItem(
      RECENT_DATA_ROOTS_KEY,
      JSON.stringify(['A', 'B', 'A', '', 3, 'C', 'D', 'E']),
    );
    expect(readRecentDataRoots()).toEqual(['A', 'B', 'C', 'D', 'E']);
    const merged = mergeRecentDataRoot(['A', 'B', 'C', 'D', 'E'], 'C');
    expect(merged).toEqual(['C', 'A', 'B', 'D', 'E']);
    expect(mergeRecentDataRoot(merged, 'F')).toEqual(['F', 'C', 'A', 'B', 'D']);
  });
});

describe('empty-state data root onboarding', () => {
  it('shows read-only scan summary, guides zero-object dirs, and requires confirmation before switching', async () => {
    const calls: string[] = [];
    vi.stubGlobal(
      'fetch',
      vi.fn(async (input: RequestInfo | URL) => {
        const url = new URL(requestUrl(input), 'http://localhost');
        calls.push(url.pathname + url.search);
        if (url.pathname === '/api/settings/scan') {
          const path = url.searchParams.get('path') ?? '';
          if (path === 'D:/old') {
            return mockResponse(
              scan({
                path: 'D:/old',
                subject_count: 2,
                series_count: 3,
                total_images: 12,
              }),
            );
          }
          return mockResponse(
            scan({ path: 'D:/data', subject_count: 0, series_count: 0, total_images: 0 }),
          );
        }
        return mockResponse({});
      }),
    );
    const onChange = vi.fn(async () => undefined);
    const onRecord = vi.fn();
    const showToast = vi.fn();
    const { unmount } = render(
      <DataRootOnboarding
        dataRoot="D:/data"
        recentRoots={['D:/data', 'D:/old']}
        onChangeDataRoot={onChange}
        onRefresh={vi.fn()}
        onRecordRecentRoot={onRecord}
        showToast={showToast}
      />,
    );
    await flush();
    expect(calls.some((item) => item.startsWith('/api/settings/scan?path=D%3A%2Fdata'))).toBe(true);
    expect(document.body.textContent).toContain('未找到标注对象');
    expect(document.body.textContent).toContain('找到 0 个对象 / 0 个序列 / 0 张图像');
    expect(document.body.textContent).toContain(
      '请放入 D:/data/<对象>/<序列>/<图像>，例如 D:/data/0001/高剂量X线/R01.jpg。',
    );
    const bodyText = document.body.textContent ?? '';
    expect(bodyText.match(/请放入/g)?.length).toBe(1);
    expect(bodyText).not.toContain('请按');
    expect(bodyText).toContain('或选择其他已有数据目录');
    expect(bodyText).toContain('目录选择会自动记住');

    const recentBtn = document.querySelector<HTMLButtonElement>('.recent-root-btn');
    expect(recentBtn?.textContent).toContain('D:/old');
    click(recentBtn);
    await flush();
    expect(document.body.textContent).toContain('待用数据目录');
    expect(document.body.textContent).toContain('找到 2 个对象 / 3 个序列 / 12 张图像');
    expect(onChange).not.toHaveBeenCalled();

    click(findButton('使用此数据目录'));
    await flush();
    expect(onChange).toHaveBeenCalledWith('D:/old');
    expect(onRecord).toHaveBeenCalledWith('D:/old');
    expect(showToast).toHaveBeenCalledWith('已切换数据目录', 'success');
    expect(document.body.textContent).not.toContain('待用数据目录');
    unmount();
  });

  it('blocks missing/invalid directories with an inline error and allows reselecting', async () => {
    vi.stubGlobal(
      'fetch',
      vi.fn(async (input: RequestInfo | URL) => {
        const url = new URL(requestUrl(input), 'http://localhost');
        if (url.pathname === '/api/settings/scan') {
          const path = url.searchParams.get('path') ?? '';
          if (path === 'D:/missing') {
            return mockResponse(
              scan({ path, exists: false, readable: false, subject_count: 0, series_count: 0, total_images: 0 }),
            );
          }
          return mockResponse(
            scan({
              path,
              subject_count: 1,
              series_count: 1,
              total_images: 4,
            }),
          );
        }
        return mockResponse({});
      }),
    );
    const originalPrompt = window.prompt;
    window.prompt = vi
      .fn()
      .mockReturnValueOnce('D:/missing')
      .mockReturnValueOnce('D:/valid');
    const onChange = vi.fn(async () => undefined);
    const { unmount } = render(
      <DataRootOnboarding
        dataRoot="D:/data"
        recentRoots={[]}
        onChangeDataRoot={onChange}
        onRefresh={vi.fn()}
        onRecordRecentRoot={vi.fn()}
        showToast={vi.fn()}
      />,
    );
    await flush();
    try {
      click(findButton('选择数据目录'));
      await flush();
      expect(document.body.textContent).toContain('无法使用此目录');
      expect(document.body.textContent).toContain('数据目录不存在');
      expect(findButton('使用此数据目录')).toBeNull();
      expect(onChange).not.toHaveBeenCalled();

      click(findButton('重新选择'));
      await flush();
      expect(document.body.textContent).toContain('待用数据目录');
      expect(document.body.textContent).toContain('找到 1 个对象 / 1 个序列 / 4 张图像');
      expect(findButton('使用此数据目录')).not.toBeNull();
    } finally {
      window.prompt = originalPrompt;
      unmount();
    }
  });

  it('shows scan failures with retry instead of pretending the directory is empty', async () => {
    let attempts = 0;
    vi.stubGlobal(
      'fetch',
      vi.fn(async (input: RequestInfo | URL) => {
        const url = new URL(requestUrl(input), 'http://localhost');
        if (url.pathname === '/api/settings/scan') {
          attempts += 1;
          if (attempts === 1) {
            return mockResponse({ error: '权限不足' }, 403);
          }
          return mockResponse(scan({ subject_count: 1, series_count: 1, total_images: 6 }));
        }
        return mockResponse({});
      }),
    );
    const { unmount } = render(
      <DataRootOnboarding
        dataRoot="D:/data"
        recentRoots={[]}
        onChangeDataRoot={vi.fn(async () => undefined)}
        onRefresh={vi.fn()}
        onRecordRecentRoot={vi.fn()}
        showToast={vi.fn()}
      />,
    );
    await flush();
    expect(document.body.textContent).toContain('权限不足');
    click(findButton('重试扫描'));
    await flush();
    expect(attempts).toBe(2);
    expect(document.body.textContent).toContain('找到 1 个对象 / 1 个序列 / 6 张图像');
    unmount();
  });
});

describe('SettingsDialog data root scan status', () => {
  it('shows read-only scan summary without blocking directory change', async () => {
    vi.stubGlobal(
      'fetch',
      vi.fn(async (input: RequestInfo | URL) => {
        const url = new URL(requestUrl(input), 'http://localhost');
        if (url.pathname === '/api/health') {
          return mockResponse({ ok: true, version: '9.9', data_root: 'D:/data' });
        }
        if (url.pathname === '/api/settings/scan') {
          return mockResponse(scan({ subject_count: 2, series_count: 4, total_images: 18 }));
        }
        return mockResponse({});
      }),
    );
    const onChangeDataRoot = vi.fn(async () => undefined);
    const { unmount } = render(
      <SettingsDialog
        dataRoot="D:/data"
        onChangeDataRoot={onChangeDataRoot}
        config={config}
        configLoading={false}
        configError={null}
        onClose={vi.fn()}
        onRetryConfig={vi.fn()}
        onSave={vi.fn(async () => config)}
        onTest={vi.fn(async () => ({ ok: true }))}
        onTestCapabilities={vi.fn(async () => ({ ok: true, tool_calling: true, vision: true }))}
      />,
    );
    await flush();
    expect(document.body.textContent).toContain('2 个对象 · 4 个序列 · 18 张图像');
    expect(findButton('检查')).not.toBeNull();
    expect(findButton('更改')).not.toBeNull();
    const originalPrompt = window.prompt;
    window.prompt = vi.fn(() => 'D:/new');
    try {
      click(findButtonContaining('更改'));
      await flush();
      expect(onChangeDataRoot).toHaveBeenCalledWith('D:/new');
    } finally {
      window.prompt = originalPrompt;
      unmount();
    }
  });

  it('shows scan error and retries via the check button', async () => {
    let scanCalls = 0;
    vi.stubGlobal(
      'fetch',
      vi.fn(async (input: RequestInfo | URL) => {
        const url = new URL(requestUrl(input), 'http://localhost');
        if (url.pathname === '/api/health') {
          return mockResponse({ ok: true, version: '1', data_root: 'D:/data' });
        }
        if (url.pathname === '/api/settings/scan') {
          scanCalls += 1;
          if (scanCalls === 1) return mockResponse({ error: '无法读取目录' }, 500);
          return mockResponse(scan({ subject_count: 1, series_count: 1, total_images: 1 }));
        }
        return mockResponse({});
      }),
    );
    const { unmount } = render(
      <SettingsDialog
        dataRoot="D:/data"
        config={config}
        configLoading={false}
        configError={null}
        onClose={vi.fn()}
        onRetryConfig={vi.fn()}
        onSave={vi.fn(async () => config)}
        onTest={vi.fn(async () => ({ ok: true }))}
        onTestCapabilities={vi.fn(async () => ({ ok: true, tool_calling: true, vision: true }))}
      />,
    );
    await flush();
    expect(document.body.textContent).toContain('无法读取目录');
    click(findButton('检查'));
    await flush();
    expect(scanCalls).toBe(2);
    expect(document.body.textContent).toContain('1 个对象 · 1 个序列 · 1 张图像');
    unmount();
  });
});

