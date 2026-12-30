import { act } from 'react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { initializeApiConfig } from '../api/client';
import { ExportDialog } from '../components/ExportDialog';
import { MissingDialog } from '../components/MissingDialog';
import { Modal } from '../components/Modal';
import { Dropdown } from '../components/Dropdown';
import { QcDialog } from '../components/QcDialog';
import { SettingsDialog } from '../components/SettingsDialog';
import { Toast } from '../components/Toast';
import { RepeatsDialog } from '../components/RepeatDialogs';
import type { AgentConfig, ExportSummary, QCResponse } from '../api/types';
import {
  click,
  findButton,
  findButtonContaining,
  flush,
  pressKey,
  render,
  setInputValue,
  submitForm,
} from './test_utils';

vi.mock('@tauri-apps/api/core', () => ({ invoke: vi.fn() }));

function mockResponse(body: unknown) {
  return {
    ok: true,
    status: 200,
    statusText: 'OK',
    text: async () => JSON.stringify(body),
  } as unknown as Response;
}

beforeEach(async () => {
  delete (window as unknown as Record<string, unknown>).__TAURI_INTERNALS__;
  delete (window as unknown as Record<string, unknown>).__TAURI__;
  await initializeApiConfig();
});

afterEach(() => {
  vi.unstubAllGlobals();
  document.body.innerHTML = '';
});

describe('Modal + Dropdown Escape layering', () => {
  it('closes only the open dropdown on first Escape and the modal on second', () => {
    const onClose = vi.fn();
    const { unmount } = render(
      <Modal title="测试弹窗" onClose={onClose}>
        <Dropdown
          value="a"
          options={[
            { value: 'a', label: 'Alpha' },
            { value: 'b', label: 'Beta' },
          ]}
          onChange={() => undefined}
          ariaLabel="测试下拉"
        />
      </Modal>,
    );
    const trigger = document.querySelector<HTMLButtonElement>(
      'button[aria-label="测试下拉"]',
    );
    expect(trigger).not.toBeNull();
    click(trigger);
    expect(document.querySelector('.dropdown-menu')).not.toBeNull();

    pressKey('Escape', trigger!);
    expect(document.querySelector('.dropdown-menu')).toBeNull();
    expect(onClose).not.toHaveBeenCalled();

    pressKey('Escape', trigger!);
    expect(onClose).toHaveBeenCalledTimes(1);
    unmount();
  });

  it('renders Toast through a portal outside the inert app shell', () => {
    const { container, unmount } = render(
      <Toast toast={{ id: 1, message: '已导出', tone: 'success' }} onDismiss={() => undefined} />,
    );
    expect(container.querySelector('.toast')).toBeNull();
    expect(document.body.querySelector('.toast')?.textContent).toContain('已导出');
    unmount();
  });
});

describe('MissingDialog confirmed protection and draft/confirm paths', () => {
  it('requires a second confirmation before overwriting a confirmed missing record', async () => {
    const onSubmit = vi.fn(async () => null);
    const onClear = vi.fn(async () => null);
    const { unmount } = render(
      <MissingDialog
        vertebra="L3"
        record={{ reason: 'occluded', review_state: 'confirmed', source: 'human' }}
        measurement={null}
        onClose={() => undefined}
        onSubmit={onSubmit}
        onClear={onClear}
      />,
    );
    click(findButton('保存草稿'));
    expect(onSubmit).not.toHaveBeenCalled();
    expect(document.body.textContent).toContain('覆盖 L3 已确认记录？');

    click(findButton('确认覆盖'));
    await flush();
    expect(onSubmit).toHaveBeenCalledWith(
      expect.objectContaining({ reason: 'occluded' }),
      { reviewState: 'draft', overwriteConfirmed: true },
    );
    unmount();
  });

  it('clears a confirmed record only after explicit confirmation', async () => {
    const onClear = vi.fn(async () => null);
    const { unmount } = render(
      <MissingDialog
        vertebra="L4"
        record={{ reason: 'blurred', review_state: 'confirmed', source: 'human' }}
        measurement={null}
        onClose={() => undefined}
        onSubmit={vi.fn(async () => null)}
        onClear={onClear}
      />,
    );
    click(findButton('清除 / 恢复'));
    expect(onClear).not.toHaveBeenCalled();
    click(findButton('确认清除'));
    await flush();
    expect(onClear).toHaveBeenCalledWith(true);
    unmount();
  });

  it('locks the overwrite confirmation while the request is in flight', async () => {
    let resolveSubmit: (value: null) => void = () => undefined;
    const onSubmit = vi.fn(
      () => new Promise<null>((resolve) => {
        resolveSubmit = resolve;
      }),
    );
    const onClose = vi.fn();
    const { unmount } = render(
      <MissingDialog
        vertebra="L3"
        record={{ reason: 'occluded', review_state: 'confirmed', source: 'human' }}
        measurement={null}
        onClose={onClose}
        onSubmit={onSubmit}
        onClear={vi.fn(async () => null)}
      />,
    );
    click(findButton('保存草稿'));
    expect(document.body.textContent).toContain('覆盖 L3 已确认记录？');
    click(findButton('确认覆盖'));
    expect(onSubmit).toHaveBeenCalledTimes(1);
    expect(findButton('确认覆盖')).toBeNull();
    pressKey('Escape');
    expect(onClose).not.toHaveBeenCalled();
    await act(async () => {
      resolveSubmit(null);
      await Promise.resolve();
    });
    expect(onClose).toHaveBeenCalled();
    unmount();
  });

  it('offers an unconfirmed confirm path that saves directly as confirmed', async () => {
    const onSubmit = vi.fn(async () => null);
    const { unmount } = render(
      <MissingDialog
        vertebra="L5"
        record={null}
        measurement={null}
        onClose={() => undefined}
        onSubmit={onSubmit}
        onClear={vi.fn(async () => null)}
      />,
    );
    submitForm(document.querySelector('form'));
    await flush();
    expect(onSubmit).toHaveBeenCalledWith(
      expect.objectContaining({ position: 'missing', direction: 'missing' }),
      { reviewState: 'confirmed', overwriteConfirmed: false },
    );
    unmount();
  });
});

describe('ExportDialog isolation and disabled states', () => {
  const summary: ExportSummary = {
    subject: '0001',
    frames: {
      total: 6,
      confirmed: 2,
      partial: 1,
      draft: 1,
      none: 2,
      with_drafts: 1,
      with_ai_drafts: 1,
    },
    measurements: { total: 10, confirmed: 8, draft: 2, ai_drafts: 1 },
    missing: { total: 1, confirmed: 1, draft: 0, ai_drafts: 0 },
    drafts_total: 2,
    ai_drafts_total: 1,
  };

  it('blocks all export buttons and does not load main summary in blind-repeat mode', async () => {
    const onExport = vi.fn(async () => null);
    const onLoadSummary = vi.fn(async () => summary);
    const { unmount } = render(
      <ExportDialog
        subject="0001"
        repeatActive="R1"
        onClose={() => undefined}
        onExport={onExport}
        onLoadSummary={onLoadSummary}
      />,
    );
    await flush();
    expect(document.body.textContent).toContain('盲标模式下不可导出主标注，请先退出盲标');
    expect(onLoadSummary).not.toHaveBeenCalled();
    expect(document.body.textContent).not.toContain('整帧确认 2');
    const options = Array.from(document.querySelectorAll<HTMLButtonElement>('.export-option'));
    expect(options.length).toBe(5);
    expect(options.every((option) => option.disabled)).toBe(true);
    click(options[0]);
    expect(onExport).not.toHaveBeenCalled();
    unmount();
  });

  it('disables export while summary is loading or failed and allows retry', async () => {
    const onLoadSummary = vi
      .fn<() => Promise<ExportSummary>>()
      .mockRejectedValueOnce(new Error('统计失败'))
      .mockResolvedValueOnce(summary);
    const { unmount } = render(
      <ExportDialog
        subject="0001"
        onClose={() => undefined}
        onExport={vi.fn(async () => null)}
        onLoadSummary={onLoadSummary}
      />,
    );
    await flush();
    expect(document.body.textContent).toContain('统计失败');
    let options = Array.from(document.querySelectorAll<HTMLButtonElement>('.export-option'));
    expect(options.slice(0, 4).every((option) => option.disabled)).toBe(true);
    expect(options[4].disabled).toBe(false);
    click(findButtonContaining('重试'));
    await flush();
    expect(onLoadSummary).toHaveBeenCalledTimes(2);
    options = Array.from(document.querySelectorAll<HTMLButtonElement>('.export-option'));
    expect(options.every((option) => !option.disabled)).toBe(true);
    expect(document.body.textContent).toContain('整帧确认 2');
    expect(document.body.textContent).toContain('已确认记录 8');
    unmount();
  });
});

describe('QcDialog scope, truncation and labels', () => {
  it('defaults to all series, can request a selected series, shows repeat/truncation hints and localizes references', async () => {
    const response: QCResponse = {
      subject: '0001',
      count: 1,
      total: 5,
      truncated: true,
      issues: [
        {
          series: 'high',
          frame: 'f1.jpg',
          vertebra: 'L3',
          kind: 'angle_jump',
          value: 12.3,
          reference: 'edge>=0.5',
          message: 'edge>=0.5',
        },
      ],
    };
    const loadIssues = vi.fn(async () => response);
    const onJump = vi.fn();
    const { unmount } = render(
      <QcDialog
        subject="0001"
        series="high"
        seriesList={[{ name: 'high', count: 2 }]}
        repeatActive="R2"
        onClose={() => undefined}
        loadIssues={loadIssues}
        onJump={onJump}
      />,
    );
    await flush();
    expect(loadIssues).toHaveBeenCalledWith({ series: undefined });
    const seriesTrigger = document.querySelector<HTMLButtonElement>(
      'button[aria-label="按序列筛选可疑记录"]',
    );
    click(seriesTrigger);
    const highOption = Array.from(document.querySelectorAll<HTMLElement>('[role="option"]')).find(
      (element) => element.textContent?.trim() === 'high',
    );
    click(highOption ?? null);
    await flush();
    expect(loadIssues).toHaveBeenCalledWith({ series: 'high' });
    expect(document.body.textContent).toContain('仅检查该副本标注');
    expect(document.body.textContent).toContain('结果已截断');
    expect(document.body.textContent).toContain('跳变幅度');
    expect(document.body.textContent).toContain('边缘贴合≥0.5');
    const duplicateCell = Array.from(document.querySelectorAll('td')).find(
      (cell) => cell.textContent === '—',
    );
    expect(duplicateCell).toBeTruthy();
    click(findButton('跳转'));
    expect(onJump).toHaveBeenCalledWith(response.issues[0]);
    unmount();
  });

  it('shows an error and retry instead of a fake empty QC result', async () => {
    const loadIssues = vi.fn(async () => {
      throw new Error('扫描失败');
    });
    const { unmount } = render(
      <QcDialog
        subject="0001"
        series="high"
        onClose={() => undefined}
        loadIssues={loadIssues}
        onJump={vi.fn()}
      />,
    );
    await flush();
    expect(document.body.textContent).toContain('扫描失败');
    expect(document.body.textContent).not.toContain('未发现可疑帧');
    expect(findButton('重试')).not.toBeNull();
    unmount();
  });
});

describe('SettingsDialog API key safety', () => {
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

  function mount(overrides: { onTest?: ReturnType<typeof vi.fn> } = {}) {
    const onTest = overrides.onTest ?? vi.fn(async () => ({ ok: true, message: 'ok' }));
    const onSave = vi.fn(async () => config);
    const onClose = vi.fn();
    const rendered = render(
      <SettingsDialog
        config={config}
        configLoading={false}
        configError={null}
        onClose={onClose}
        onRetryConfig={vi.fn()}
        onSave={onSave}
        onTest={onTest}
        onTestCapabilities={vi.fn(async () => ({ ok: true, tool_calling: true, vision: true }))}
      />,
    );
    return { ...rendered, onTest, onSave, onClose };
  }

  it('clears the key input and stops sending saved key when base URL changes', async () => {
    vi.stubGlobal(
      'fetch',
      vi.fn(async () => mockResponse({ ok: true, version: '1', data_root: 'D:/data' })),
    );
    const { onTest, unmount } = mount();
    await flush();
    const keyInput = document.querySelector<HTMLInputElement>('#settings-api-key')!;
    setInputValue(keyInput, 'sk-secret');
    expect(keyInput.value).toBe('sk-secret');

    const baseInput = document.querySelector<HTMLInputElement>('#settings-base-url')!;
    setInputValue(baseInput, 'https://other.example/v1');
    expect(keyInput.value).toBe('');
    expect(document.body.textContent).toContain('Base URL 已变更');

    click(findButtonContaining('测试连接'));
    await flush();
    expect(onTest).toHaveBeenCalledWith(
      expect.objectContaining({ base_url: 'https://other.example/v1' }),
    );
    const overrides = onTest.mock.calls[0][0] as Record<string, unknown>;
    expect(overrides.api_key).toBeUndefined();
    unmount();
  });

  it('clears the key on preset switch and restores saved custom values', async () => {
    vi.stubGlobal(
      'fetch',
      vi.fn(async () => mockResponse({ ok: true, version: '1', data_root: 'D:/data' })),
    );
    const customConfig: AgentConfig = {
      ...config,
      base_url: 'https://custom.example/v1',
      model: 'custom-model',
    };
    const { unmount } = render(
      <SettingsDialog
        config={customConfig}
        configLoading={false}
        configError={null}
        onClose={vi.fn()}
        onRetryConfig={vi.fn()}
        onSave={vi.fn(async () => customConfig)}
        onTest={vi.fn(async () => ({ ok: true }))}
        onTestCapabilities={vi.fn(async () => ({ ok: true, tool_calling: true, vision: true }))}
      />,
    );
    await flush();
    const keyInput = document.querySelector<HTMLInputElement>('#settings-api-key')!;
    const baseInput = document.querySelector<HTMLInputElement>('#settings-base-url')!;
    setInputValue(keyInput, 'sk-custom');
    const presetTrigger = document.querySelector<HTMLButtonElement>(
      'button[aria-label="服务预设"]',
    );
    click(presetTrigger);
    const openaiOption = Array.from(document.querySelectorAll<HTMLElement>('[role="option"]')).find(
      (element) => element.textContent?.trim() === 'OpenAI',
    );
    click(openaiOption ?? null);
    expect(keyInput.value).toBe('');
    expect(baseInput.value).toBe('https://api.openai.com/v1');
    expect(document.body.textContent).toContain('Base URL 已变更');

    click(presetTrigger);
    const customOption = Array.from(document.querySelectorAll<HTMLElement>('[role="option"]')).find(
      (element) => element.textContent?.trim() === '自定义',
    );
    click(customOption ?? null);
    expect(baseInput.value).toBe('https://custom.example/v1');
    expect(document.querySelector<HTMLInputElement>('#settings-model')!.value).toBe(
      'custom-model',
    );
    unmount();
  });

  it('requires confirmation before clearing the saved key', async () => {
    vi.stubGlobal(
      'fetch',
      vi.fn(async () => mockResponse({ ok: true, version: '1', data_root: 'D:/data' })),
    );
    const { onSave, unmount } = mount();
    await flush();
    click(findButton('清除'));
    expect(document.body.textContent).toContain('清除已保存的 API Key？');
    click(findButton('确认清除'));
    expect(document.querySelector<HTMLInputElement>('#settings-api-key')!.placeholder).toContain(
      '保存后清除',
    );
    submitForm(document.querySelector('form'));
    await flush();
    expect(onSave).toHaveBeenCalledWith(expect.objectContaining({ clear_api_key: true }));
    unmount();
  });

  it('keeps cancel/close available while connection test is running', async () => {
    vi.stubGlobal(
      'fetch',
      vi.fn(async () => mockResponse({ ok: true, version: '1', data_root: 'D:/data' })),
    );
    const pending = new Promise<{ ok: boolean; message: string }>(() => undefined);
    const onTest = vi.fn(() => pending);
    const { onClose, unmount } = mount({ onTest });
    await flush();
    click(findButtonContaining('测试连接'));
    const cancel = findButton('取消');
    expect(cancel?.disabled).toBe(false);
    const close = document.querySelector<HTMLButtonElement>('button[aria-label="关闭"]');
    expect(close?.disabled).toBe(false);
    click(cancel);
    expect(onClose).toHaveBeenCalled();
    unmount();
  });

  it('changes the data directory through the directory picker callback', async () => {
    vi.stubGlobal(
      'fetch',
      vi.fn(async () => mockResponse({ ok: true, version: '1', data_root: 'D:/data' })),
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
        onTest={vi.fn(async () => ({ ok: true, message: 'ok' }))}
        onTestCapabilities={vi.fn(async () => ({ ok: true, tool_calling: true, vision: true }))}
      />,
    );
    await flush();
    const originalPrompt = window.prompt;
    window.prompt = vi.fn(() => 'D:/new-data');
    try {
      click(findButton('更改'));
      await flush();
      expect(window.prompt).toHaveBeenCalled();
      expect(onChangeDataRoot).toHaveBeenCalledWith('D:/new-data');
    } finally {
      window.prompt = originalPrompt;
      unmount();
    }
  });

  it('shows a visible enable label and copyable data directory', async () => {
    vi.stubGlobal(
      'fetch',
      vi.fn(async () => mockResponse({ ok: true, version: '1', data_root: 'D:/data' })),
    );
    const { unmount } = mount();
    await flush();
    expect(document.body.textContent).toContain('启用 AI 助手');
    const code = document.querySelector<HTMLElement>('.settings-data-row code');
    expect(code?.getAttribute('tabindex')).toBe('0');
    expect(findButton('复制')).not.toBeNull();
    unmount();
  });
});

describe('RepeatsDialog cross-frame repeat enumeration', () => {
  it('lists existing repeat copies even when the current frame has no repeat file', async () => {
    const onRefresh = vi.fn(async () => ['R1']);
    const { unmount } = render(
      <RepeatsDialog
        frameLabel="0001 · high · f1.jpg"
        activeRepeat={null}
        repeatIds={['R1']}
        onClose={() => undefined}
        onSwitch={vi.fn()}
        onStart={vi.fn(async () => null)}
        onRefresh={onRefresh}
        onDelete={vi.fn(async () => null)}
        onOpenCompare={vi.fn()}
        onOpenAggregate={vi.fn()}
      />,
    );
    await flush();
    expect(onRefresh).toHaveBeenCalled();
    const selector = document.querySelector<HTMLButtonElement>(
      'button[aria-label="切换盲标副本"]',
    );
    click(selector);
    expect(document.body.textContent).toContain('R1');
    expect(document.body.textContent).toContain('删除后可撤销恢复');
    unmount();
  });
});
