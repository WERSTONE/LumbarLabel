import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { initializeApiConfig } from '../api/client';
import type {
  AgentConfig,
  McpClientKind,
  McpConfigResponse,
  TemplateLibraryEntry,
  TemplateLibraryImportResponse,
  TemplateVariant,
} from '../api/types';
import { McpConfigDialog } from '../components/McpConfigDialog';
import { SettingsDialog } from '../components/SettingsDialog';
import { TemplateImportDialog } from '../components/TemplateImportDialog';
import { click, findButton, findButtonContaining, flush, render, setInputValue } from './test_utils';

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

function variant(version: number, source: string, active = false): TemplateVariant {
  return {
    vertebra: 'L3',
    version,
    source_image: source,
    active,
    angle_deg: 0,
    sign: 1,
    area_px2: 100,
    linear_size_px: 10,
    centroid: [0, 0],
    contour: [],
  };
}

function libraryEntry(overrides: Partial<TemplateLibraryEntry> = {}): TemplateLibraryEntry {
  return {
    id: 'e1',
    name: '组A',
    source_subject: '0002',
    created_at: '2025-01-02T03:04:05Z',
    vertebrae: ['L3', 'L4'],
    templates: {
      L3: [variant(1, 'D:/src/L3.jpg', true)],
      L4: [variant(1, 'D:/src/L4.jpg')],
    },
    ...overrides,
  };
}

function mcpResponse(client: McpClientKind): McpConfigResponse {
  const labels: Record<McpClientKind, string> = {
    claude: 'Claude Desktop',
    cursor: 'Cursor',
    vscode: 'VS Code',
    generic: '通用 JSON',
  };
  const warnings = client === 'cursor' ? ['未检测到已打包的 lumbarlabel-mcp'] : [];
  const config = {
    mcpServers: {
      lumbarlabel: {
        command: 'lumbarlabel-mcp',
        args: ['--stdio'],
        env: { LUMBARLABEL_DATA: 'D:/data' },
      },
    },
  };
  return {
    client,
    client_label: labels[client],
    command: 'lumbarlabel-mcp',
    args: ['--stdio'],
    env: { LUMBARLABEL_DATA: 'D:/data' },
    config,
    config_json: JSON.stringify(config, null, 2),
    config_paths: ['C:/Users/me/AppData/Roaming/Claude/claude_desktop_config.json'],
    mode: client === 'claude' ? 'bundled' : 'dev',
    packaged_available: client === 'claude',
    warnings,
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
  document.body.innerHTML = '';
});

describe('TemplateImportDialog shared library', () => {
  it('switches modes, saves current templates with overwrite and refreshes entries', async () => {
    let entries: TemplateLibraryEntry[] = [];
    const saveBodies: Array<Record<string, unknown>> = [];
    vi.stubGlobal(
      'fetch',
      vi.fn(async (input: RequestInfo | URL, init?: RequestInit) => {
        const url = new URL(requestUrl(input), 'http://localhost');
        if (url.pathname === '/api/template-library' && (!init?.method || init.method === 'GET')) {
          return mockResponse({ entries });
        }
        if (url.pathname === '/api/template-library/save') {
          const body = JSON.parse(String(init?.body)) as Record<string, unknown>;
          saveBodies.push(body);
          const entry = libraryEntry({
            id: 'saved-1',
            name: String(body.name),
            source_subject: '0001',
            vertebrae: (body.vertebrae as string[]) ?? [],
            templates: { L3: [variant(1, 'D:/current/L3.jpg')] },
          });
          entries = [entry];
          return mockResponse({ ok: true, entry });
        }
        return mockResponse({});
      }),
    );
    const onImported = vi.fn();
    const onClose = vi.fn();
    const { unmount } = render(
      <TemplateImportDialog
        subject="0001"
        subjects={['0001', '0002']}
        existingTemplates={{
          L3: [variant(1, 'D:/current/L3.jpg')],
          L4: [variant(1, 'D:/current/L4.jpg')],
        }}
        onClose={onClose}
        onImported={onImported}
      />,
    );
    click(findButton('共享模板库'));
    await flush(3);
    expect(document.body.textContent).toContain('模板库为空');

    click(findButtonContaining('保存当前对象模板到库'));
    const nameInput = document.querySelector<HTMLInputElement>('input[aria-label="模板组名称"]');
    expect(nameInput?.value).toBe('0001 模板');
    expect(document.querySelector<HTMLInputElement>('input[aria-label="保存 L3 模板"]')?.checked).toBe(true);
    expect(document.querySelector<HTMLInputElement>('input[aria-label="保存 L4 模板"]')?.checked).toBe(true);
    click(document.querySelector<HTMLInputElement>('input[aria-label="保存 L4 模板"]'));
    setInputValue(nameInput, '新模板组');
    const overwriteLabel = Array.from(document.querySelectorAll<HTMLLabelElement>('label')).find((label) =>
      label.textContent?.includes('覆盖同名模板组'),
    );
    click(overwriteLabel?.querySelector<HTMLInputElement>('input[type="checkbox"]') ?? null);
    click(findButton('保存到模板库'));
    await flush(4);

    expect(saveBodies).toEqual([
      {
        subject: '0001',
        name: '新模板组',
        vertebrae: ['L3'],
        overwrite: true,
      },
    ]);
    expect(document.body.textContent).toContain('已保存模板组“新模板组”到共享库');
    expect(document.body.textContent).toContain('新模板组');
    expect(document.body.textContent).toContain('来源对象 0001');
    expect(onImported).not.toHaveBeenCalled();
    unmount();
  });

  it('shows load error with retry, imports selected entry, and keeps errors visible', async () => {
    let libraryCalls = 0;
    const importBodies: Array<Record<string, unknown>> = [];
    const importedResponse: TemplateLibraryImportResponse = {
      ok: true,
      subject: '0001',
      source_subject: '0002',
      imported: { L3: [{ version: 1, source_image: 'D:/src/L3.jpg' }] },
      skipped: [],
      templates: {},
      entry_id: 'e1',
      entry_name: '组A',
    };
    vi.stubGlobal(
      'fetch',
      vi.fn(async (input: RequestInfo | URL, init?: RequestInit) => {
        const url = new URL(requestUrl(input), 'http://localhost');
        if (url.pathname === '/api/template-library') {
          libraryCalls += 1;
          if (libraryCalls === 1) return mockResponse({ error: '模板库损坏' }, 500);
          return mockResponse({ entries: [libraryEntry()] });
        }
        if (url.pathname === '/api/template-library/import') {
          const body = JSON.parse(String(init?.body)) as Record<string, unknown>;
          importBodies.push(body);
          if (importBodies.length === 1) {
            return mockResponse({ error: '写入失败' }, 500);
          }
          return mockResponse(importedResponse);
        }
        return mockResponse({});
      }),
    );
    const onImported = vi.fn();
    const onClose = vi.fn();
    const { unmount } = render(
      <TemplateImportDialog
        subject="0001"
        subjects={['0001', '0002']}
        existingTemplates={{ L3: [variant(1, 'D:/target/L3.jpg')] }}
        onClose={onClose}
        onImported={onImported}
      />,
    );
    click(findButton('共享模板库'));
    await flush(3);
    expect(document.body.textContent).toContain('读取模板库失败');
    click(findButton('重试'));
    await flush(3);
    expect(document.body.textContent).toContain('组A');
    expect(document.body.textContent).toContain('来源对象 0002');
    expect(document.body.textContent).toContain('1 个变体：v1 当前 · L3.jpg');

    click(document.querySelector<HTMLInputElement>('input[aria-label="选择模板组 组A"]'));
    expect(document.querySelector<HTMLInputElement>('input[aria-label="导入 L3 模板"]')?.checked).toBe(true);
    expect(document.querySelector<HTMLInputElement>('input[aria-label="导入 L4 模板"]')?.checked).toBe(true);
    expect(document.body.textContent).toContain('目标已有模板，默认跳过同名来源');
    click(document.querySelector<HTMLInputElement>('input[aria-label="导入 L4 模板"]'));
    const overwriteLabel = Array.from(document.querySelectorAll<HTMLLabelElement>('label')).find((label) =>
      label.textContent?.includes('覆盖目标中同来源模板'),
    );
    click(overwriteLabel?.querySelector<HTMLInputElement>('input[type="checkbox"]') ?? null);
    click(findButton('导入模板'));
    await flush(3);
    expect(document.body.textContent).toContain('导入失败：写入失败');
    expect(onImported).not.toHaveBeenCalled();
    expect(onClose).not.toHaveBeenCalled();

    click(findButton('导入模板'));
    await flush(3);
    expect(importBodies.at(-1)).toEqual({
      subject: '0001',
      entry_id: 'e1',
      vertebrae: ['L3'],
      overwrite_existing: true,
    });
    expect(onImported).toHaveBeenCalledWith(importedResponse);
    expect(onClose).toHaveBeenCalled();
    unmount();
  });

  it('confirms before deleting a library entry and clears selection', async () => {
    const entryA = libraryEntry({ id: 'e1', name: '组A' });
    const entryB = libraryEntry({ id: 'e2', name: '组B', source_subject: '0003' });
    const deleteBodies: Array<Record<string, unknown>> = [];
    vi.stubGlobal(
      'fetch',
      vi.fn(async (input: RequestInfo | URL, init?: RequestInit) => {
        const url = new URL(requestUrl(input), 'http://localhost');
        if (url.pathname === '/api/template-library') {
          return mockResponse({ entries: [entryA, entryB] });
        }
        if (url.pathname === '/api/template-library/delete') {
          const body = JSON.parse(String(init?.body)) as Record<string, unknown>;
          deleteBodies.push(body);
          return mockResponse({ ok: true, entries: [entryB] });
        }
        return mockResponse({});
      }),
    );
    const { unmount } = render(
      <TemplateImportDialog
        subject="0001"
        subjects={['0002']}
        onClose={vi.fn()}
        onImported={vi.fn()}
      />,
    );
    click(findButton('共享模板库'));
    await flush(3);
    click(document.querySelector<HTMLInputElement>('input[aria-label="选择模板组 组A"]'));
    expect(document.querySelectorAll('.template-library-entry.is-selected')).toHaveLength(1);

    click(document.querySelector<HTMLButtonElement>('button[aria-label="删除模板组 组A"]'));
    expect(document.body.textContent).toContain('删除模板组“组A”？');
    expect(document.body.textContent).toContain('不会修改任何对象中已保存的模板或标注');
    expect(deleteBodies).toHaveLength(0);
    const panels = document.querySelectorAll('.modal-panel');
    const confirmPanel = panels[panels.length - 1];
    click(findButton('删除', confirmPanel));
    await flush(4);

    expect(deleteBodies).toEqual([{ id: 'e1' }]);
    expect(document.body.textContent).toContain('组B');
    expect(document.body.textContent).not.toContain('删除模板组“组A”？');
    expect(document.querySelectorAll('.template-library-entry.is-selected')).toHaveLength(0);
    expect(document.body.textContent).toContain('已删除模板组“组A”');
    unmount();
  });
});

describe('McpConfigDialog', () => {
  it('loads client config, copies/downloads JSON, shows warnings and switches clients', async () => {
    const requests: string[] = [];
    vi.stubGlobal(
      'fetch',
      vi.fn(async (input: RequestInfo | URL) => {
        const url = new URL(requestUrl(input), 'http://localhost');
        requests.push(url.pathname + url.search);
        if (url.pathname === '/api/mcp/config') {
          const client = (url.searchParams.get('client') ?? 'claude') as McpClientKind;
          return mockResponse(mcpResponse(client));
        }
        return mockResponse({});
      }),
    );
    const previousClipboard = Object.getOwnPropertyDescriptor(navigator, 'clipboard');
    const writeText = vi.fn(async () => undefined);
    Object.defineProperty(navigator, 'clipboard', {
      configurable: true,
      value: { writeText },
    });
    const originalCreate = URL.createObjectURL;
    const originalRevoke = URL.revokeObjectURL;
    URL.createObjectURL = vi.fn(() => 'blob:mock') as typeof URL.createObjectURL;
    URL.revokeObjectURL = vi.fn() as typeof URL.revokeObjectURL;
    let downloaded = '';
    const clickSpy = vi
      .spyOn(HTMLAnchorElement.prototype, 'click')
      .mockImplementation(function (this: HTMLAnchorElement) {
        downloaded = this.download;
      });
    try {
      const onClose = vi.fn();
      const { unmount } = render(<McpConfigDialog onClose={onClose} />);
      await flush(3);
      expect(requests[0]).toContain('/api/mcp/config?client=claude');
      expect(document.body.textContent).toContain('MCP 配置向导');
      expect(document.body.textContent).toContain('已打包 · lumbarlabel-mcp');
      expect(document.body.textContent).toContain('lumbarlabel-mcp --stdio');
      expect(document.body.textContent).toContain('LUMBARLABEL_DATA=D:/data');
      expect(document.body.textContent).toContain('"mcpServers"');
      expect(document.body.textContent).toContain('claude_desktop_config.json');
      expect(document.body.textContent).toContain('仅本机 stdio 通信，不开放端口');
      expect(document.body.textContent).toContain('不会自动确认或覆盖已确认记录');
      expect(document.body.textContent).toContain('不显示或包含任何 API Key');

      click(findButton('复制配置'));
      await flush();
      expect(writeText).toHaveBeenCalledWith(
        expect.stringContaining('"mcpServers"'),
      );
      expect(document.body.textContent).toContain('已复制');

      click(findButton('下载配置 JSON'));
      expect(downloaded).toBe('lumbarlabel-mcp-claude.json');

      click(findButton('Cursor'));
      await flush(3);
      expect(requests.some((entry) => entry.includes('/api/mcp/config?client=cursor'))).toBe(true);
      expect(document.body.textContent).toContain('开发环境 · lumbarlabel-mcp');
      expect(document.body.textContent).toContain('未检测到已打包的 lumbarlabel-mcp');

      click(findButton('关闭'));
      expect(onClose).toHaveBeenCalled();
      unmount();
    } finally {
      clickSpy.mockRestore();
      URL.createObjectURL = originalCreate;
      URL.revokeObjectURL = originalRevoke;
      if (previousClipboard) {
        Object.defineProperty(navigator, 'clipboard', previousClipboard);
      } else {
        delete (navigator as unknown as Record<string, unknown>).clipboard;
      }
    }
  });

  it('shows an error and retries the config request', async () => {
    let calls = 0;
    vi.stubGlobal(
      'fetch',
      vi.fn(async (input: RequestInfo | URL) => {
        const url = new URL(requestUrl(input), 'http://localhost');
        if (url.pathname === '/api/mcp/config') {
          calls += 1;
          if (calls === 1) return mockResponse({ error: '配置生成失败' }, 500);
          return mockResponse(mcpResponse('generic'));
        }
        return mockResponse({});
      }),
    );
    const { unmount } = render(<McpConfigDialog onClose={vi.fn()} />);
    await flush(3);
    expect(document.body.textContent).toContain('加载 MCP 配置失败');
    expect(document.body.textContent).toContain('配置生成失败');
    click(findButtonContaining('重试'));
    await flush(3);
    expect(calls).toBe(2);
    expect(document.body.textContent).toContain('"mcpServers"');
    expect(document.body.textContent).toContain('通用 JSON');
    unmount();
  });
});

describe('SettingsDialog MCP wizard entry', () => {
  it('shows the config wizard button only when the handler is provided', async () => {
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
    vi.stubGlobal(
      'fetch',
      vi.fn(async () => mockResponse({ ok: true, version: '1', data_root: 'D:/data' })),
    );
    const onOpenMcpConfig = vi.fn();
    const first = render(
      <SettingsDialog
        config={config}
        configLoading={false}
        configError={null}
        onClose={vi.fn()}
        onRetryConfig={vi.fn()}
        onSave={vi.fn(async () => config)}
        onTest={vi.fn(async () => ({ ok: true }))}
        onTestCapabilities={vi.fn(async () => ({ ok: true, tool_calling: true, vision: true }))}
        onOpenMcpConfig={onOpenMcpConfig}
      />,
    );
    await flush(2);
    const wizardButton = findButtonContaining('配置向导');
    expect(wizardButton).not.toBeNull();
    click(wizardButton);
    expect(onOpenMcpConfig).toHaveBeenCalledTimes(1);
    first.unmount();

    const second = render(
      <SettingsDialog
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
    await flush(2);
    expect(findButtonContaining('配置向导')).toBeNull();
    second.unmount();
  });
});
