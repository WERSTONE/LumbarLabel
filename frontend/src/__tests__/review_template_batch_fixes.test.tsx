import { act, useState } from 'react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { initializeApiConfig } from '../api/client';
import type {
  BatchPreviewResponse,
  FrameInfo,
  ReviewQueueItem,
  ReviewQueueResponse,
  TemplateLibraryEntry,
  TemplateVariant,
} from '../api/types';
import { BatchDialog } from '../components/BatchDialog';
import { BatchPreviewPanel } from '../components/BatchPreviewPanel';
import { Filmstrip } from '../components/Filmstrip';
import {
  ReviewQueueDialog,
  reviewQueueReloadLimit,
} from '../components/ReviewQueueDialog';
import { TemplateImportDialog } from '../components/TemplateImportDialog';
import {
  click,
  findButton,
  flush,
  pressKey,
  render,
} from './test_utils';

vi.mock('@tauri-apps/api/core', () => ({ invoke: vi.fn() }));

const apiMockState = vi.hoisted(() => ({
  reviewQueueImpl: null as
    | null
    | ((params: { limit?: number; offset?: number; kind?: string }) => Promise<unknown>),
}));

vi.mock('../api/client', async (importOriginal) => {
  const actual = await importOriginal<typeof import('../api/client')>();
  return {
    ...actual,
    fetchReviewQueue: (
      params: Parameters<typeof actual.fetchReviewQueue>[0],
    ) => {
      if (apiMockState.reviewQueueImpl) {
        return apiMockState.reviewQueueImpl(params) as ReturnType<
          typeof actual.fetchReviewQueue
        >;
      }
      return actual.fetchReviewQueue(params);
    },
  };
});

function mockResponse(body: unknown, status = 200) {
  return {
    ok: status >= 200 && status < 300,
    status,
    statusText: status >= 400 ? 'Error' : 'OK',
    text: async () => JSON.stringify(body),
  } as unknown as Response;
}

function requestUrl(input: RequestInfo | URL): string {
  return typeof input === 'string'
    ? input
    : input instanceof URL
      ? input.href
      : input.url;
}

function largeQueue(count: number): ReviewQueueItem[] {
  const list: ReviewQueueItem[] = Array.from({ length: count }, (_, index) => ({
    ...baseItem,
    frame: `f${String(index).padStart(4, '0')}.jpg`,
  }));
  // Keep the logical queue/state size for refresh-limit calculations while
  // bounding jsdom DOM work to the first 20 rows.
  const renderedRows = Math.min(20, list.length);
  list.map = ((callback: (item: ReviewQueueItem, index: number, array: ReviewQueueItem[]) => unknown, thisArg?: unknown) => {
    const result: unknown[] = [];
    for (let index = 0; index < renderedRows; index += 1) {
      result.push(callback.call(thisArg, list[index], index, list));
    }
    return result;
  }) as typeof list.map;
  return list;
}

const baseItem: ReviewQueueItem = {
  subject: '0001',
  series: 'high',
  frame: 'f0000.jpg',
  vertebra: 'L3',
  record_type: 'measurement',
  review_state: 'draft',
  source: 'llm',
  ai: true,
  angle_deg: 3.2,
  lam: 1.1,
};

function queueResponse(
  overrides: Partial<ReviewQueueResponse>,
): ReviewQueueResponse {
  return {
    subject: '0001',
    count: overrides.items?.length ?? 0,
    offset: 0,
    total: overrides.items?.length ?? 0,
    truncated: false,
    counts: {
      all: overrides.total ?? overrides.items?.length ?? 0,
      ai_drafts: 1,
      manual_drafts: 1,
      missing_drafts: 0,
      frames: 1,
    },
    items: [],
    ...overrides,
  };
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

function libraryEntry(
  overrides: Partial<TemplateLibraryEntry> = {},
): TemplateLibraryEntry {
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

const DAY_FRAMES = Array.from({ length: 10 }, (_, index) => {
  const number = 291 + index;
  return `f${String(number).padStart(4, '0')}.jpg`;
});

function batchPreview(
  overrides: Partial<BatchPreviewResponse> = {},
): BatchPreviewResponse {
  return {
    ok: true,
    subject: '0001',
    series: 'high',
    frame: 'f0001.jpg',
    repeat: null,
    count_requested: 12,
    count_actual: 10,
    all_templates: false,
    vertebrae: ['L3'],
    frames: DAY_FRAMES.map((frame, index) => ({
      frame,
      index: index + 1,
      planned: index < 2 ? ['L3'] : [],
      overwritten: index === 0 ? ['L4'] : index === 1 ? ['L5'] : [],
      skipped: [{ vertebra: 'L1', reason: 'confirmed' }],
    })),
    total_planned: 2,
    total_overwritten: 2,
    total_skipped: 10,
    ...overrides,
  };
}

function makeFrames(count: number): FrameInfo[] {
  return Array.from({ length: count }, (_, index) => ({
    name: `f${index + 1}.jpg`,
    stem: `f${index + 1}`,
    status: index % 2 === 0 ? 'confirmed' : 'none',
  }));
}

beforeEach(async () => {
  delete (window as unknown as Record<string, unknown>).__TAURI_INTERNALS__;
  delete (window as unknown as Record<string, unknown>).__TAURI__;
  await initializeApiConfig();
});

afterEach(() => {
  apiMockState.reviewQueueImpl = null;
  vi.unstubAllGlobals();
  document.body.innerHTML = '';
});

describe('ReviewQueueDialog regression fixes', () => {
  it('caps refresh limit at 2000 for queues larger than 2000 items and keeps position and selection', async () => {
    const items = largeQueue(2001);
    const refreshedItems = largeQueue(2000);
    expect(reviewQueueReloadLimit(2001)).toBe(2000);
    expect(reviewQueueReloadLimit(5000)).toBe(2000);
    const requests: Array<{ limit?: number; offset?: number; kind?: string }> = [];
    apiMockState.reviewQueueImpl = async (params) => {
      requests.push({ ...params });
      if ((params.limit ?? 500) > 2000) {
        throw new Error('limit must be between 1 and 2000');
      }
      if (params.limit === 2000) {
        return queueResponse({ total: 2020, items: refreshedItems });
      }
      return queueResponse({ total: 2020, items });
    };
    vi.stubGlobal(
      'fetch',
      vi.fn(async () => mockResponse({ ok: true })),
    );

    const onNotify = vi.fn();
    const { unmount } = render(
      <ReviewQueueDialog
        subject="0001"
        onClose={() => undefined}
        onJump={() => undefined}
        onChanged={() => undefined}
        onNotify={onNotify}
      />,
    );
    await flush();
    expect(document.body.textContent).toContain('已载入 2001 条');

    click(
      document.querySelector<HTMLInputElement>(
        'input[aria-label="选择 f0000.jpg L3 measurement"]',
      ),
    );
    expect(document.body.textContent).toContain('已选 1 条');

    const wrap = document.querySelector<HTMLDivElement>('.review-queue-wrap')!;
    wrap.scrollTop = 320;
    click(findButton('接受'));
    await flush(8);

    expect(requests.some((request) => request.limit === 2000)).toBe(true);
    expect(requests.every((request) => (request.limit ?? 500) <= 2000)).toBe(true);
    expect(document.body.textContent).not.toContain('limit must be between');
    expect(document.body.textContent).not.toContain('加载失败');
    expect(document.body.textContent).toContain('已载入 2000 条');
    expect(document.body.textContent).toContain('已选 1 条');
    expect(wrap.scrollTop).toBe(320);
    expect(onNotify).toHaveBeenCalledWith('已接受 L3 草稿', 'success');
    unmount();
  }, 30000);

  it('keeps shortcuts working while a row checkbox is focused and hides zero counts on initial error', async () => {
    vi.stubGlobal(
      'fetch',
      vi.fn(async (input: RequestInfo | URL) => {
        const url = requestUrl(input);
        if (url.includes('/review/queue')) {
          return mockResponse(
            queueResponse({
              total: 2,
              items: [
                baseItem,
                {
                  ...baseItem,
                  frame: 'f0002.jpg',
                  vertebra: 'L4',
                  ai: false,
                },
              ],
            }),
          );
        }
        return mockResponse({ ok: true });
      }),
    );
    const onJump = vi.fn();
    const { unmount } = render(
      <ReviewQueueDialog
        subject="0001"
        onClose={() => undefined}
        onJump={onJump}
        onChanged={() => undefined}
        onNotify={() => undefined}
      />,
    );
    await flush();

    const checkbox = document.querySelector<HTMLInputElement>(
      'input[aria-label="选择 f0000.jpg L3 measurement"]',
    )!;
    checkbox.focus();
    expect(document.activeElement).toBe(checkbox);
    pressKey('j', checkbox);
    expect(document.querySelector('tr.is-active')?.textContent).toContain(
      'f0002.jpg',
    );
    checkbox.focus();
    pressKey('k', checkbox);
    expect(document.querySelector('tr.is-active')?.textContent).toContain(
      'f0000.jpg',
    );
    checkbox.focus();
    pressKey('Enter', checkbox);
    expect(onJump).toHaveBeenCalledWith(
      expect.objectContaining({ frame: 'f0000.jpg' }),
    );
    unmount();

    vi.stubGlobal(
      'fetch',
      vi.fn(async () => mockResponse({ error: '队列读取失败' }, 500)),
    );
    const failed = render(
      <ReviewQueueDialog
        subject="0001"
        onClose={() => undefined}
        onJump={() => undefined}
        onChanged={() => undefined}
        onNotify={() => undefined}
      />,
    );
    await flush();
    expect(document.body.textContent).toContain('加载失败');
    expect(document.body.textContent).toContain('队列读取失败');
    expect(document.body.textContent).not.toContain('共 0 条');
    expect(document.body.textContent).not.toContain('已载入 0 条');
    failed.unmount();
  });
});

describe('Template library and import fixes', () => {
  it('opens directly in library mode, keeps import action outside the list, and links overwrite copy', async () => {
    const fetchMock = vi.fn(async (input: RequestInfo | URL) => {
      const url = new URL(requestUrl(input), 'http://localhost');
      if (url.pathname === '/api/template-library') {
        return mockResponse({ entries: [libraryEntry()] });
      }
      return mockResponse({});
    });
    vi.stubGlobal('fetch', fetchMock);
    const { unmount } = render(
      <TemplateImportDialog
        subject="0001"
        subjects={['0001', '0002']}
        existingTemplates={{ L3: [variant(1, 'D:/target/L3.jpg')] }}
        initialMode="library"
        onClose={vi.fn()}
        onImported={vi.fn()}
      />,
    );
    await flush(3);
    const libraryButton = findButton('共享模板库');
    expect(libraryButton?.getAttribute('aria-pressed')).toBe('true');
    expect(fetchMock.mock.calls.some((call) => requestUrl(call[0] as RequestInfo).includes('/api/template-library'))).toBe(true);

    click(
      document.querySelector<HTMLInputElement>(
        'input[aria-label="选择模板组 组A"]',
      ),
    );
    await flush();
    const list = document.querySelector('.template-library-list');
    const importButton = findButton('导入模板');
    expect(importButton).not.toBeNull();
    expect(list?.contains(importButton)).toBe(false);
    expect(
      document.querySelector('.template-library-import-dock')?.contains(importButton),
    ).toBe(true);
    expect(document.body.textContent).toContain('目标已有模板，默认跳过同名来源');
    expect(document.body.textContent).toContain('目标无模板');
    expect(document.body.textContent).toContain(
      '将覆盖 0 个 / 跳过 1 个同名来源模板',
    );

    const overwriteLabel = Array.from(
      document.querySelectorAll<HTMLLabelElement>('label'),
    ).find((label) => label.textContent?.includes('覆盖目标中同来源模板'));
    click(
      overwriteLabel?.querySelector<HTMLInputElement>('input[type="checkbox"]') ??
        null,
    );
    expect(document.body.textContent).toContain('将覆盖同名来源模板');
    expect(document.body.textContent).toContain(
      '将覆盖 1 个 / 跳过 0 个同名来源模板',
    );
    unmount();
  });
});

describe('Batch overwrite drafts and preview details', () => {
  it('sends overwriteDrafts through preview/submit and shows ranges, tail frames, and overwrite rows', async () => {
    const onPreview = vi.fn(
      async (_count: number, _allTemplates: boolean, overwriteDrafts: boolean) =>
        batchPreview({
          overwrite_drafts: overwriteDrafts,
          total_overwritten: overwriteDrafts ? 2 : 0,
          frames: DAY_FRAMES.map((frame, index) => ({
            frame,
            index: index + 1,
            planned: index < 2 ? ['L3'] : [],
            overwritten:
              overwriteDrafts && index < 2
                ? [index === 0 ? 'L4' : 'L5']
                : [],
            skipped: [{ vertebra: 'L1', reason: 'confirmed' }],
          })),
        }),
    );
    const onSubmit = vi.fn(async () => null);
    const onClose = vi.fn();
    const { unmount } = render(
      <BatchDialog
        vertebra="L3"
        onClose={onClose}
        onPreview={onPreview}
        onSubmit={onSubmit}
      />,
    );
    await flush();
    expect(onPreview).toHaveBeenCalledWith(5, false, false);
    const label = Array.from(
      document.querySelectorAll<HTMLLabelElement>('label'),
    ).find((item) =>
      item.textContent?.includes('覆盖已有草稿（已确认记录与缺失记录仍跳过）'),
    );
    const checkbox = label?.querySelector<HTMLInputElement>('input[type="checkbox"]');
    expect(checkbox?.checked).toBe(false);
    click(checkbox ?? null);
    await flush();
    expect(checkbox?.checked).toBe(true);
    expect(onPreview).toHaveBeenLastCalledWith(5, false, true);
    expect(document.body.textContent).toContain(
      '实际范围：f0291.jpg–f0300.jpg · 共 10 帧',
    );
    expect(document.body.textContent).toContain(
      '仅预览前 8 帧，另有 2 帧（至 f0300.jpg）',
    );
    expect(document.body.textContent).toContain('覆盖 2 条已有草稿');
    expect(document.body.textContent).toContain('覆盖 L4');
    expect(document.body.textContent).toContain('计划 L3');
    expect(document.body.textContent).toContain('跳过 1（已确认）');
    expect(document.body.textContent).toContain('已到序列末尾');
    expect(findButton('生成草稿')?.disabled).toBe(false);
    click(findButton('生成草稿'));
    await flush();
    expect(onSubmit).toHaveBeenCalledWith(5, false, true);
    unmount();
  });

  it('allows submit when only existing drafts can be overwritten and tolerates missing overwritten fields', async () => {
    const frames = [
      {
        frame: 'f0010.jpg',
        index: 1,
        planned: [],
        overwritten: ['L3'],
        skipped: [],
      },
    ];
    const previewWithoutTotal = {
      ok: true,
      subject: '0001',
      series: 'high',
      frame: 'f0001.jpg',
      repeat: null,
      count_requested: 1,
      count_actual: 1,
      all_templates: false,
      vertebrae: ['L3'],
      frames,
      total_planned: 0,
      total_skipped: 0,
    } as BatchPreviewResponse;
    const onPreview = vi.fn(async () => previewWithoutTotal);
    const { unmount } = render(
      <BatchDialog
        vertebra="L3"
        onClose={vi.fn()}
        onPreview={onPreview}
        onSubmit={vi.fn(async () => null)}
      />,
    );
    await flush();
    expect(document.body.textContent).toContain('覆盖 1 条已有草稿');
    expect(document.body.textContent).not.toContain('目标帧没有可生成的草稿');
    expect(findButton('生成草稿')?.disabled).toBe(false);
    unmount();

    const panel = render(
      <BatchPreviewPanel
        preview={previewWithoutTotal}
        loading={false}
        error={null}
        onRetry={vi.fn()}
      />,
    );
    expect(document.body.textContent).toContain('覆盖 1 条已有草稿');
    expect(document.body.textContent).toContain('覆盖 L3');
    panel.unmount();
  });
});

describe('Filmstrip jump behavior', () => {
  it('uses instant scrolling for far jumps and immediately mounts the active cell', async () => {
    const frames = makeFrames(300);
    let setFrame!: (name: string) => void;
    function Harness() {
      const [currentFrame, updateFrame] = useState<string | null>('f1.jpg');
      setFrame = updateFrame;
      return (
        <Filmstrip
          subject="0001"
          series="high"
          frames={frames}
          currentFrame={currentFrame}
          context={null}
          onSelectFrame={updateFrame}
        />
      );
    }
    const { unmount } = render(<Harness />);
    const scroll = document.querySelector<HTMLElement>('.film-scroll')!;
    Object.defineProperty(scroll, 'clientWidth', {
      configurable: true,
      value: 600,
    });
    const scrollTo = vi.fn((options: ScrollToOptions) => {
      if (typeof options.left === 'number') scroll.scrollLeft = options.left;
    });
    Object.defineProperty(scroll, 'scrollTo', {
      configurable: true,
      value: scrollTo,
    });
    act(() => {
      setFrame('f250.jpg');
    });
    await flush();
    expect(scrollTo).toHaveBeenCalledWith(
      expect.objectContaining({ behavior: 'auto' }),
    );
    expect(scroll.scrollLeft).toBeGreaterThan(0);
    expect(
      document.querySelector(
        '.film-cell-wrap[data-frame="f250.jpg"] .film-cell.is-active',
      ),
    ).not.toBeNull();
    const activeImg = document.querySelector<HTMLImageElement>(
      '[data-frame="f250.jpg"] img',
    );
    expect(activeImg?.getAttribute('loading')).toBe('eager');
    expect(activeImg?.getAttribute('fetchpriority')).toBe('high');
    const otherImg = document.querySelector<HTMLImageElement>(
      '[data-frame="f248.jpg"] img',
    );
    expect(otherImg?.getAttribute('loading')).toBe('lazy');
    unmount();
  });

  it('keeps smooth scrolling for nearby jumps and waits for scroll events to move the window', async () => {
    const frames = makeFrames(100);
    let setFrame!: (name: string) => void;
    function Harness() {
      const [currentFrame, updateFrame] = useState<string | null>('f1.jpg');
      setFrame = updateFrame;
      return (
        <Filmstrip
          subject="0001"
          series="high"
          frames={frames}
          currentFrame={currentFrame}
          context={null}
          onSelectFrame={updateFrame}
        />
      );
    }
    const { unmount } = render(<Harness />);
    const scroll = document.querySelector<HTMLElement>('.film-scroll')!;
    Object.defineProperty(scroll, 'clientWidth', {
      configurable: true,
      value: 600,
    });
    scroll.scrollLeft = 0;
    act(() => {
      scroll.dispatchEvent(new Event('scroll'));
    });
    const scrollTo = vi.fn();
    Object.defineProperty(scroll, 'scrollTo', {
      configurable: true,
      value: scrollTo,
    });
    act(() => {
      setFrame('f16.jpg');
    });
    await flush();
    expect(scrollTo).toHaveBeenCalledTimes(1);
    const options = scrollTo.mock.calls[0][0] as ScrollToOptions;
    expect(options.behavior).toBe('smooth');
    expect(options.left).toBeGreaterThan(0);
    expect(scroll.scrollLeft).toBe(0);
    expect(document.querySelector('[data-frame="f16.jpg"]')).toBeNull();
    scroll.scrollLeft = options.left!;
    act(() => {
      scroll.dispatchEvent(new Event('scroll'));
    });
    expect(document.querySelector('[data-frame="f16.jpg"]')).not.toBeNull();
    unmount();
  });
});
