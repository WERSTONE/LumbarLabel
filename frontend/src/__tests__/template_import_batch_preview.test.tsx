import { act } from 'react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { initializeApiConfig } from '../api/client';
import type {
  BatchPreviewResponse,
  TemplateImportResponse,
  TemplateListResponse,
  TemplateVariant,
} from '../api/types';
import { BatchDialog } from '../components/BatchDialog';
import { TemplateImportDialog } from '../components/TemplateImportDialog';
import { useWorkflowActions } from '../hooks/appState/useWorkflowActions';
import { click, findButton, flush, render, setInputValue } from './test_utils';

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

function preview(overrides: Partial<BatchPreviewResponse> = {}): BatchPreviewResponse {
  const frames = Array.from({ length: 10 }, (_, index) => ({
    frame: `f${index + 2}.jpg`,
    index: index + 1,
    planned: ['L3'],
    skipped: [{ vertebra: 'L4', reason: 'confirmed' }],
  }));
  return {
    ok: true,
    subject: '0001',
    series: 'high',
    frame: 'f1.jpg',
    repeat: null,
    count_requested: 12,
    count_actual: 10,
    all_templates: false,
    vertebrae: ['L3'],
    frames,
    total_planned: 10,
    total_skipped: 10,
    ...overrides,
  };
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

describe('TemplateImportDialog', () => {
  it('shows an empty state when there are no other subjects', () => {
    const { unmount } = render(
      <TemplateImportDialog
        subject="0001"
        subjects={['0001']}
        onClose={vi.fn()}
        onImported={vi.fn()}
      />,
    );
    expect(document.body.textContent).toContain('没有其他对象可导入');
    expect(findButton('导入模板')).toBeNull();
    unmount();
  });

  it('loads source templates, defaults all source vertebrae checked, and imports with overwrite option', async () => {
    const fetchMock = vi.fn(async (input: RequestInfo | URL, init?: RequestInit) => {
      const url = new URL(requestUrl(input), 'http://localhost');
      if (url.pathname === '/api/templates') {
        const list: TemplateListResponse = {
          subject: url.searchParams.get('subject') ?? '',
          templates: {
            L3: [variant(1, 'D:/src/L3.jpg', true), variant(2, 'D:/src/L3b.jpg')],
            L4: [variant(1, 'D:/src/L4.jpg')],
          },
        };
        return mockResponse(list);
      }
      if (url.pathname === '/api/templates/import') {
        expect(JSON.parse(String(init?.body))).toEqual({
          subject: '0001',
          source_subject: '0002',
          vertebrae: ['L3'],
          overwrite_existing: true,
        });
        const result: TemplateImportResponse = {
          ok: true,
          subject: '0001',
          source_subject: '0002',
          imported: { L3: [{ version: 1, source_image: 'D:/src/L3.jpg' }] },
          skipped: [{ vertebra: 'L4', source_image: 'D:/src/L4.jpg', reason: 'already_exists' }],
          templates: {},
        };
        return mockResponse(result);
      }
      return mockResponse({});
    });
    vi.stubGlobal('fetch', fetchMock);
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
    const trigger = document.querySelector<HTMLButtonElement>(
      'button[aria-label="选择来源对象"]',
    );
    click(trigger);
    const option = Array.from(document.querySelectorAll<HTMLElement>('[role="option"]')).find(
      (element) => element.textContent?.trim() === '0002',
    );
    click(option ?? null);
    await flush();
    expect(fetchMock).toHaveBeenCalled();
    expect(document.body.textContent).toContain('v1 当前 · L3.jpg');
    expect(document.body.textContent).toContain('目标已有模板，默认跳过同名来源');
    expect(
      document.querySelector<HTMLInputElement>('input[aria-label="导入 L3 模板"]')?.checked,
    ).toBe(true);
    expect(
      document.querySelector<HTMLInputElement>('input[aria-label="导入 L4 模板"]')?.checked,
    ).toBe(true);

    click(document.querySelector<HTMLInputElement>('input[aria-label="导入 L4 模板"]'));
    const overwrite = Array.from(document.querySelectorAll<HTMLLabelElement>('label'))
      .find((label) => label.textContent?.includes('覆盖目标中同来源模板'))
      ?.querySelector<HTMLInputElement>('input[type="checkbox"]');
    expect(overwrite?.checked).toBe(false);
    expect(document.body.textContent).toContain('目标已有模板，默认跳过同名来源');
    expect(document.body.textContent).toContain('将覆盖 0 个 / 跳过 1 个同名来源模板');
    click(overwrite ?? null);
    expect(overwrite?.checked).toBe(true);
    expect(document.body.textContent).toContain('将覆盖同名来源模板');
    expect(document.body.textContent).toContain('将覆盖 1 个 / 跳过 0 个同名来源模板');

    click(findButton('导入模板'));
    await flush();
    expect(onImported).toHaveBeenCalledWith(
      expect.objectContaining({ ok: true, source_subject: '0002' }),
    );
    expect(onClose).toHaveBeenCalled();
    unmount();
  });

  it('keeps the dialog open and shows an error when import fails', async () => {
    vi.stubGlobal(
      'fetch',
      vi.fn(async (input: RequestInfo | URL) => {
        const url = new URL(requestUrl(input), 'http://localhost');
        if (url.pathname === '/api/templates') {
          return mockResponse({
            subject: '0002',
            templates: { L3: [variant(1, 'D:/src/L3.jpg')] },
          });
        }
        if (url.pathname === '/api/templates/import') {
          return mockResponse({ error: '写入模板失败' }, 500);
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
        onClose={onClose}
        onImported={onImported}
      />,
    );
    click(document.querySelector('button[aria-label="选择来源对象"]'));
    click(
      Array.from(document.querySelectorAll<HTMLElement>('[role="option"]')).find(
        (element) => element.textContent?.trim() === '0002',
      ) ?? null,
    );
    await flush();
    click(findButton('导入模板'));
    await flush();
    expect(onClose).not.toHaveBeenCalled();
    expect(onImported).not.toHaveBeenCalled();
    expect(document.body.textContent).toContain('写入模板失败');
    unmount();
  });

  it('disables submit when the source has no templates or selection is empty', async () => {
    vi.stubGlobal(
      'fetch',
      vi.fn(async (input: RequestInfo | URL) => {
        const url = new URL(requestUrl(input), 'http://localhost');
        if (url.pathname === '/api/templates') {
          return mockResponse({ subject: '0002', templates: {} });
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
    click(document.querySelector('button[aria-label="选择来源对象"]'));
    click(
      Array.from(document.querySelectorAll<HTMLElement>('[role="option"]')).find(
        (element) => element.textContent?.trim() === '0002',
      ) ?? null,
    );
    await flush();
    expect(document.body.textContent).toContain('来源对象没有可导入的模板');
    expect(findButton('导入模板')?.disabled).toBe(true);
    unmount();
  });
});

describe('BatchDialog preview', () => {
  it('auto-loads preview, lists at most 8 frames, and submits after preview succeeds', async () => {
    const onPreview = vi.fn(async () => preview());
    const onSubmit = vi.fn(async () => null);
    const onClose = vi.fn();
    const { unmount } = render(
      <BatchDialog
        vertebra="L3"
        repeatId="R1"
        onClose={onClose}
        onPreview={onPreview}
        onSubmit={onSubmit}
      />,
    );
    expect(document.body.textContent).toContain('盲标副本 R1');
    await flush();
    expect(onPreview).toHaveBeenCalledWith(5, false, false);
    expect(document.body.textContent).toContain('将生成 10 条草稿，涉及 10 帧');
    expect(document.body.textContent).toContain('已到序列末尾');
    expect(document.querySelectorAll('.batch-preview-row').length).toBe(8);
    expect(document.body.textContent).toContain('另有 2 帧');
    const submit = findButton('生成草稿');
    expect(submit?.disabled).toBe(false);
    click(submit);
    await flush();
    expect(onSubmit).toHaveBeenCalledWith(5, false, false);
    expect(onClose).toHaveBeenCalled();
    unmount();
  });

  it('disables submit when no drafts are planned and validates invalid counts without requesting', async () => {
    const onPreview = vi.fn(async () => preview({ total_planned: 0, total_skipped: 2, frames: [] }));
    const onSubmit = vi.fn(async () => null);
    const { unmount } = render(
      <BatchDialog
        vertebra="L3"
        onClose={vi.fn()}
        onPreview={onPreview}
        onSubmit={onSubmit}
      />,
    );
    await flush();
    expect(document.body.textContent).toContain('目标帧没有可生成的草稿');
    expect(findButton('生成草稿')?.disabled).toBe(true);
    expect(onPreview).toHaveBeenCalledTimes(1);

    setInputValue(document.querySelector<HTMLInputElement>('#batch-count'), '0');
    await flush();
    expect(document.body.textContent).toContain('后续帧数需在 1–50 之间');
    expect(onPreview).toHaveBeenCalledTimes(1);
    expect(findButton('生成草稿')?.disabled).toBe(true);
    unmount();
  });

  it('shows preview errors with retry and reloads when scope changes', async () => {
    const onPreview = vi
      .fn<() => Promise<BatchPreviewResponse>>()
      .mockRejectedValueOnce(new Error('统计失败'))
      .mockResolvedValueOnce(preview({ total_planned: 3, total_skipped: 1, count_requested: 5, count_actual: 5, frames: [] }))
      .mockResolvedValueOnce(preview({ total_planned: 4, total_skipped: 0, count_requested: 5, count_actual: 5, frames: [] }));
    const { unmount } = render(
      <BatchDialog
        vertebra="L3"
        onClose={vi.fn()}
        onPreview={onPreview}
        onSubmit={vi.fn(async () => null)}
      />,
    );
    await flush();
    expect(document.body.textContent).toContain('统计失败');
    expect(findButton('生成草稿')?.disabled).toBe(true);
    click(findButton('重试预览'));
    await flush();
    expect(onPreview).toHaveBeenCalledTimes(2);
    expect(document.body.textContent).toContain('将生成 3 条草稿');
    expect(findButton('生成草稿')?.disabled).toBe(false);

    click(document.querySelector('button[aria-label="批量应用范围"]'));
    click(
      Array.from(document.querySelectorAll<HTMLElement>('[role="option"]')).find(
        (element) => element.textContent?.trim() === '全部已有模板',
      ) ?? null,
    );
    await flush();
    expect(onPreview).toHaveBeenLastCalledWith(5, true, false);
    expect(document.body.textContent).toContain('将生成 4 条草稿');
    unmount();
  });
});

describe('useWorkflowActions batchPreview', () => {
  function makeHarness() {
    const busyRef = { current: null as string | null };
    const activeRepeatRef = { current: 'R1' as string | null };
    const showToast = vi.fn();
    const core = {
      candidateRef: { current: null },
      templateDraftRef: { current: null },
      busyRef,
      subjectRef: { current: '0001' },
      seriesRef: { current: 'high' },
      frameRef: { current: 'f1.jpg' },
      framesRef: { current: [] },
      contextRef: { current: null },
      selectedRef: { current: null },
      activeRepeatRef,
      repeatIdsRef: { current: [] },
      branchesRef: { current: [] },
      subjectTokenRef: { current: 0 },
      framesTokenRef: { current: 0 },
      contextTokenRef: { current: 0 },
      setSubject: vi.fn(),
      setSeriesList: vi.fn(),
      setSeries: vi.fn(),
      setFrames: vi.fn(),
      setFrame: vi.fn(),
      setContext: vi.fn(),
      setContextError: vi.fn(),
      setFramesLoading: vi.fn(),
      setFramesError: vi.fn(),
      showToast,
      beginBusy: vi.fn(() => true),
      endBusy: vi.fn(),
      applyCandidate: vi.fn(),
      applyTemplateDraft: vi.fn(),
      applyHistory: vi.fn(),
      applyBranches: vi.fn(),
      setRepeatState: vi.fn(),
      setRepeatIdsBoth: vi.fn(),
      setActiveVertebra: vi.fn(),
      setSelection: vi.fn(),
    };
    const nav = {
      loadContextFor: vi.fn(async () => null),
      openSeriesFrame: vi.fn(async () => null),
      refreshFrameListOnly: vi.fn(async () => []),
      refreshHistory: vi.fn(async () => undefined),
    };
    return { core, nav, showToast };
  }

  it('posts preview request with current scope and maps failures through safeErrorMessage', async () => {
    const fetchMock = vi.fn(async (input: RequestInfo | URL, init?: RequestInit) => {
      const url = new URL(requestUrl(input), 'http://localhost');
      expect(url.pathname).toBe('/api/measurements/batch_preview');
      expect(JSON.parse(String(init?.body))).toEqual({
        subject: '0001',
        series: 'high',
        frame: 'f1.jpg',
        vertebra: 'L3',
        count: 5,
        repeat: 'R1',
        all_templates: true,
        overwrite_drafts: false,
      });
      return mockResponse(preview());
    });
    vi.stubGlobal('fetch', fetchMock);
    const { core, nav } = makeHarness();
    let actions!: ReturnType<typeof useWorkflowActions>;
    function Harness() {
      actions = useWorkflowActions(core as never, nav as never);
      return null;
    }
    const { unmount } = render(<Harness />);
    let result: BatchPreviewResponse | null = null;
    await act(async () => {
      result = await actions.batchPreview('L3', 5, true);
    });
    expect(result).toMatchObject({ ok: true, total_planned: 10 });
    expect(fetchMock).toHaveBeenCalledTimes(1);

    vi.stubGlobal(
      'fetch',
      vi.fn(async () => mockResponse({ error: '预览失败' }, 500)),
    );
    let failure: unknown = null;
    await act(async () => {
      try {
        await actions.batchPreview('L3', 5, false);
      } catch (error) {
        failure = error;
      }
    });
    expect(String((failure as Error).message)).toContain('预览失败');
    unmount();
  });

  it('forwards overwrite_drafts for preview/apply and reports overwritten drafts in toast', async () => {
    const bodies: Array<Record<string, unknown>> = [];
    const fetchMock = vi.fn(async (input: RequestInfo | URL, init?: RequestInit) => {
      const url = new URL(requestUrl(input), 'http://localhost');
      const body = init?.body
        ? (JSON.parse(String(init.body)) as Record<string, unknown>)
        : {};
      if (url.pathname === '/api/measurements/batch_preview') {
        bodies.push(body);
        return mockResponse(preview({ total_overwritten: 2 }));
      }
      if (url.pathname === '/api/measurements/batch_apply') {
        bodies.push(body);
        return mockResponse({ ok: true, created: 1, overwritten: 2, skipped: 1, failed: 0 });
      }
      return mockResponse({});
    });
    vi.stubGlobal('fetch', fetchMock);
    const { core, nav, showToast } = makeHarness();
    let actions!: ReturnType<typeof useWorkflowActions>;
    function Harness() {
      actions = useWorkflowActions(core as never, nav as never);
      return null;
    }
    const { unmount } = render(<Harness />);
    await act(async () => {
      await actions.batchPreview('L3', 5, false, true);
    });
    await act(async () => {
      await actions.batchApply('L3', 5, false, true);
    });
    expect(bodies[0]).toMatchObject({
      overwrite_drafts: true,
      all_templates: false,
    });
    expect(bodies[1]).toMatchObject({
      overwrite_drafts: true,
      all_templates: false,
    });
    expect(showToast).toHaveBeenCalledWith(
      expect.stringContaining('覆盖 2 条已有草稿'),
      'success',
    );
    unmount();
  });
});

