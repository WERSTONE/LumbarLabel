import { act } from 'react';
import { createRoot } from 'react-dom/client';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { initializeApiConfig } from '../api/client';
import type {
  AgentConfig,
  DataRootScanResponse,
  McpConfigResponse,
} from '../api/types';
import { Canvas } from '../components/Canvas';
import { McpConfigDialog } from '../components/McpConfigDialog';
import { SettingsDialog } from '../components/SettingsDialog';
import {
  click,
  findButton,
  findButtonContaining,
  flush,
  nextFrame,
  pressKey,
  render,
  setInputValue,
  submitForm,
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

function requestUrl(input: RequestInfo | URL): string {
  return typeof input === 'string' ? input : input instanceof URL ? input.href : input.url;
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

function installFetch(
  options: {
    mcp?: () => Response;
  } = {},
) {
  const fetchMock = vi.fn(async (input: RequestInfo | URL) => {
    const url = new URL(requestUrl(input), 'http://localhost');
    if (url.pathname === '/api/health') {
      return mockResponse({ ok: true, version: '9.9', data_root: 'D:/data' });
    }
    if (url.pathname === '/api/settings/scan') {
      return mockResponse(scan({ path: url.searchParams.get('path') ?? 'D:/data' }));
    }
    if (url.pathname === '/api/mcp/config') {
      return options.mcp?.() ?? mockResponse(mcpResponse());
    }
    return mockResponse({});
  });
  vi.stubGlobal('fetch', fetchMock);
  return fetchMock;
}

function renderSettings(overrides: Partial<Parameters<typeof SettingsDialog>[0]> = {}) {
  const onClose = vi.fn();
  const onSave = vi.fn(async () => baseConfig);
  const rendered = render(
    <SettingsDialog
      dataRoot="D:/data"
      config={baseConfig}
      configLoading={false}
      configError={null}
      onClose={onClose}
      onRetryConfig={vi.fn()}
      onSave={onSave}
      onTest={vi.fn(async () => ({ ok: true, message: 'ok' }))}
      onTestCapabilities={vi.fn(async () => ({ ok: true, tool_calling: true, vision: true }))}
      {...overrides}
    />,
  );
  return { ...rendered, onClose, onSave };
}

function selectPreset(label: string) {
  const trigger = document.querySelector<HTMLButtonElement>('button[aria-label="服务预设"]');
  click(trigger);
  const option = Array.from(document.querySelectorAll<HTMLElement>('[role="option"]')).find(
    (element) => element.textContent?.trim() === label,
  );
  click(option ?? null);
}

function renderCanvas(overrides: Partial<Parameters<typeof Canvas>[0]> = {}) {
  return render(
    <Canvas
      context={null}
      subject="0001"
      series="high"
      frame="f1.jpg"
      selected={null}
      overlay
      invert={false}
      crosshair={false}
      onionSkin={false}
      labelMode="full"
      imageMode="enhanced"
      candidate={null}
      templateDraft={null}
      activeRepeat={null}
      imageNonce={0}
      contextLoading={false}
      contextError={null}
      onRetryContext={vi.fn()}
      onSelect={vi.fn()}
      onEdit={vi.fn()}
      onCandidateTransform={vi.fn()}
      onCandidateStage={vi.fn()}
      onZoomChange={vi.fn()}
      onDraftAddPoint={vi.fn()}
      onDraftCloseContour={vi.fn()}
      onDraftDragVertex={vi.fn()}
      onDraftInsertVertex={vi.fn()}
      onDraftDeleteVertex={vi.fn()}
      onDraftPickArcVertex={vi.fn()}
      {...overrides}
    />,
  );
}

beforeEach(async () => {
  delete (window as unknown as Record<string, unknown>).__TAURI_INTERNALS__;
  delete (window as unknown as Record<string, unknown>).__TAURI__;
  window.localStorage.clear();
  await initializeApiConfig();
});

afterEach(() => {
  vi.unstubAllGlobals();
  vi.restoreAllMocks();
  window.localStorage.clear();
  document.body.innerHTML = '';
});

describe('SettingsDialog focus, layout and key confirmation', () => {
  it('keeps actions fixed outside the scroll area and focuses Base URL when config is already loaded', async () => {
    installFetch();
    const { unmount } = renderSettings();
    await flush(3);
    await nextFrame();
    const scroll = document.querySelector('.settings-scroll');
    expect(scroll).not.toBeNull();
    expect(scroll?.querySelector('.settings-actions')).toBeNull();
    expect(document.querySelector('.settings-footer .settings-actions')).not.toBeNull();
    expect(document.activeElement?.id).toBe('settings-base-url');
    unmount();
  });

  it('focuses Base URL after asynchronous config loading completes', async () => {
    installFetch();
    const container = document.createElement('div');
    document.body.appendChild(container);
    const root = createRoot(container);
    const common = {
      dataRoot: 'D:/data',
      onClose: vi.fn(),
      onRetryConfig: vi.fn(),
      onSave: vi.fn(async () => baseConfig),
      onTest: vi.fn(async () => ({ ok: true })),
      onTestCapabilities: vi.fn(async () => ({
        ok: true,
        tool_calling: true,
        vision: true,
      })),
    };
    act(() => {
      root.render(
        <SettingsDialog {...common} config={null} configLoading configError={null} />,
      );
    });
    await flush(2);
    expect(document.activeElement?.id).not.toBe('settings-base-url');
    act(() => {
      root.render(
        <SettingsDialog
          {...common}
          config={baseConfig}
          configLoading={false}
          configError={null}
        />,
      );
    });
    await flush(3);
    await nextFrame();
    expect(document.activeElement?.id).toBe('settings-base-url');
    act(() => root.unmount());
    container.remove();
  });

  it('uses a nested confirmation for clearing the key and preserves unsaved edits on Escape', async () => {
    installFetch();
    const { unmount } = renderSettings();
    await flush(2);
    setInputValue(document.querySelector('#settings-model'), 'unsaved-model');

    const clearButton = findButton('清除');
    expect(clearButton).not.toBeNull();
    click(clearButton);
    await flush(5);
    await nextFrame();
    expect(document.body.textContent).toContain('清除已保存的 API Key？');
    const panels = document.querySelectorAll('.modal-panel');
    const confirmPanel = panels[panels.length - 1];
    expect(confirmPanel.textContent).toContain('取消');
    expect(document.activeElement?.textContent?.trim()).toBe('取消');

    pressKey('Escape');
    await flush(5);
    await nextFrame();
    expect(document.querySelectorAll('.modal-panel')).toHaveLength(1);
    expect(document.body.textContent).not.toContain('清除已保存的 API Key？');
    expect(document.querySelector<HTMLInputElement>('#settings-model')?.value).toBe(
      'unsaved-model',
    );
    expect(document.activeElement?.textContent?.trim()).toBe('清除');

    click(findButton('清除'));
    await flush(5);
    await nextFrame();
    const panelsAgain = document.querySelectorAll('.modal-panel');
    const confirmAgain = panelsAgain[panelsAgain.length - 1];
    click(findButton('确认清除', confirmAgain));
    await flush(5);
    await nextFrame();
    expect(document.querySelectorAll('.modal-panel')).toHaveLength(1);
    expect(
      document.querySelector<HTMLInputElement>('#settings-api-key')?.getAttribute('placeholder'),
    ).toContain('保存后清除');
    expect(document.querySelector<HTMLInputElement>('#settings-model')?.value).toBe(
      'unsaved-model',
    );
    expect(document.activeElement?.textContent?.trim()).toBe('撤销清除');
    unmount();
  });

  it('auto-closes after changing data root when clean, and keeps dirty AI edits visible', async () => {
    installFetch();
    const originalPrompt = window.prompt;
    window.prompt = vi.fn(() => 'D:/new-root');
    try {
      const clean = renderSettings({ onChangeDataRoot: vi.fn(async () => undefined) });
      await flush(2);
      click(findButton('更改'));
      await flush(3);
      expect(clean.onClose).toHaveBeenCalledTimes(1);
      clean.unmount();

      const dirty = renderSettings({ onChangeDataRoot: vi.fn(async () => undefined) });
      await flush(2);
      setInputValue(document.querySelector('#settings-model'), 'dirty-model');
      click(findButton('更改'));
      await flush(3);
      expect(dirty.onClose).not.toHaveBeenCalled();
      expect(document.body.textContent).toContain('已切换到新数据目录：D:/new-root');
      expect(document.body.textContent).toContain('未保存的 AI 设置');
      expect(document.querySelector<HTMLInputElement>('#settings-model')?.value).toBe(
        'dirty-model',
      );
      const closeAndView = findButton('关闭设置并查看目录');
      expect(closeAndView).not.toBeNull();
      click(closeAndView);
      expect(dirty.onClose).toHaveBeenCalledTimes(1);
      dirty.unmount();
    } finally {
      window.prompt = originalPrompt;
    }
  });

  it('switches preset to custom on manual base/model edits and explains invalid fields', async () => {
    installFetch();
    const { unmount, onSave } = renderSettings();
    await flush(2);
    const presetTrigger = () =>
      document.querySelector<HTMLButtonElement>('button[aria-label="服务预设"]');
    expect(presetTrigger()?.textContent).toContain('OpenAI');

    setInputValue(document.querySelector('#settings-base-url'), 'https://custom.example/v1');
    expect(presetTrigger()?.textContent).toContain('自定义');

    selectPreset('OpenAI');
    expect(presetTrigger()?.textContent).toContain('OpenAI');
    setInputValue(document.querySelector('#settings-model'), 'custom-model');
    expect(presetTrigger()?.textContent).toContain('自定义');

    const form = document.querySelector<HTMLFormElement>('form');
    expect(form?.noValidate).toBe(true);
    setInputValue(document.querySelector('#settings-max-steps'), '1');
    expect(document.body.textContent).toContain('最大步骤需为 2–40 的整数');
    const saveButton = findButton('保存');
    expect(saveButton?.disabled).toBe(true);
    submitForm(form);
    await flush(2);
    expect(onSave).not.toHaveBeenCalled();

    setInputValue(document.querySelector('#settings-max-steps'), '2.5');
    expect(document.body.textContent).toContain('最大步骤需为 2–40 的整数');
    setInputValue(document.querySelector('#settings-max-steps'), '41');
    expect(document.body.textContent).toContain('最大步骤需为 2–40 的整数');
    setInputValue(document.querySelector('#settings-max-steps'), '40');
    expect(document.body.textContent).not.toContain('最大步骤需为 2–40 的整数');
    expect(findButton('保存')?.disabled).toBe(false);
    unmount();

    const emptyModel = renderSettings({
      config: { ...baseConfig, model: '' },
    });
    await flush(2);
    expect(document.body.textContent).toContain('请填写模型名称');
    expect(findButton('保存')?.disabled).toBe(true);
    expect(document.querySelector('.settings-save-reason')?.textContent).toContain(
      '请填写模型名称',
    );
    emptyModel.unmount();
  });
});

describe('SettingsDialog MCP command and wizard', () => {
  it('shows and copies the actual MCP command without leaking tokens or repo paths', async () => {
    installFetch();
    const previousClipboard = Object.getOwnPropertyDescriptor(navigator, 'clipboard');
    const writeText = vi.fn(async () => undefined);
    Object.defineProperty(navigator, 'clipboard', {
      configurable: true,
      value: { writeText },
    });
    try {
      const { unmount } = renderSettings();
      await flush(3);
      const commandCode = document.querySelector('code[aria-label="MCP 启动命令"]');
      const expected = '"C:/Program Files/LumbarLabel/lumbarlabel-mcp.exe" --stdio';
      expect(commandCode?.textContent).toBe(expected);
      expect(document.body.textContent).not.toContain('secret-token');
      expect(document.body.textContent).not.toContain('docs/mcp.md');
      expect(document.body.textContent).toContain('完整配置与客户端示例请使用配置向导');
      const mcpSection = document.querySelector('section[aria-label="MCP 服务"]');
      click(findButton('复制', mcpSection ?? document));
      await flush();
      expect(writeText).toHaveBeenCalledWith(expected);
      unmount();
    } finally {
      if (previousClipboard) {
        Object.defineProperty(navigator, 'clipboard', previousClipboard);
      } else {
        delete (navigator as unknown as Record<string, unknown>).clipboard;
      }
    }
  });

  it('falls back to the example command on failure and still opens the wizard without closing settings', async () => {
    installFetch({ mcp: () => mockResponse({ error: '命令读取失败' }, 500) });
    const onOpenMcpConfig = vi.fn();
    const { unmount, onClose } = renderSettings({ onOpenMcpConfig });
    await flush(3);
    expect(document.body.textContent).toContain('示例命令（仅源码根目录可用）');
    expect(document.querySelector('code[aria-label="MCP 启动命令"]')?.textContent).toBe(
      'cargo run --manifest-path backend/Cargo.toml -p lumbarlabel-mcp -- --stdio',
    );
    const wizard = findButtonContaining('配置向导');
    expect(wizard).not.toBeNull();
    click(wizard);
    expect(onOpenMcpConfig).toHaveBeenCalledTimes(1);
    expect(onClose).not.toHaveBeenCalled();
    unmount();
  });

  it('keeps the MCP wizard close action outside its scroll area', async () => {
    installFetch();
    const { unmount } = render(<McpConfigDialog onClose={vi.fn()} />);
    await flush(3);
    const scroll = document.querySelector('.mcp-config-scroll');
    expect(scroll).not.toBeNull();
    expect(scroll?.querySelector('.modal-actions')).toBeNull();
    expect(document.querySelector('.mcp-config-actions')).not.toBeNull();
    unmount();
  });
});

describe('Canvas retry behavior', () => {
  class FakeImage {
    static mode: 'load' | 'error' = 'load';
    static created = 0;
    decoding = '';
    onload: (() => void) | null = null;
    onerror: (() => void) | null = null;
    naturalWidth = 100;
    naturalHeight = 80;
    width = 100;
    height = 80;
    private source = '';

    constructor() {
      FakeImage.created += 1;
    }

    get src() {
      return this.source;
    }

    set src(value: string) {
      this.source = value;
      queueMicrotask(() => {
        if (FakeImage.mode === 'load') this.onload?.();
        else this.onerror?.();
      });
    }
  }

  it('reloads both image and context from the image error retry', async () => {
    FakeImage.mode = 'error';
    FakeImage.created = 0;
    vi.stubGlobal('Image', FakeImage);
    vi.spyOn(HTMLCanvasElement.prototype, 'getContext').mockReturnValue(null);
    const onRetryContext = vi.fn();
    const { unmount } = renderCanvas({ onRetryContext });
    await flush(3);
    expect(document.body.textContent).toContain('图像载入失败');
    expect(FakeImage.created).toBe(1);
    FakeImage.mode = 'load';
    click(findButton('重试'));
    await flush(4);
    expect(onRetryContext).toHaveBeenCalledTimes(1);
    expect(FakeImage.created).toBeGreaterThanOrEqual(2);
    expect(document.body.textContent).not.toContain('图像载入失败');
    unmount();
  });

  it('reloads both image and context from the context error retry', async () => {
    FakeImage.mode = 'load';
    FakeImage.created = 0;
    vi.stubGlobal('Image', FakeImage);
    vi.spyOn(HTMLCanvasElement.prototype, 'getContext').mockReturnValue(null);
    const onRetryContext = vi.fn();
    const { unmount } = renderCanvas({
      onRetryContext,
      contextError: '当前帧载入失败，请检查数据目录。',
    });
    await flush(3);
    expect(document.body.textContent).toContain('当前帧载入失败');
    expect(FakeImage.created).toBe(1);
    click(findButtonContaining('重试'));
    await flush(4);
    expect(onRetryContext).toHaveBeenCalledTimes(1);
    expect(FakeImage.created).toBeGreaterThanOrEqual(2);
    unmount();
  });
});
