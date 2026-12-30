import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { initializeApiConfig } from '../api/client';
import { ReviewQueueDialog } from '../components/ReviewQueueDialog';
import type { ReviewQueueItem, ReviewQueueResponse } from '../api/types';
import {
  click,
  findButton,
  findButtonContaining,
  flush,
  pressKey,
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

const counts = {
  all: 2,
  ai_drafts: 1,
  manual_drafts: 1,
  missing_drafts: 1,
  frames: 2,
};

const itemA: ReviewQueueItem = {
  subject: '0001',
  series: 'high',
  frame: 'f1.jpg',
  vertebra: 'L3',
  record_type: 'measurement',
  review_state: 'draft',
  source: 'llm',
  ai: true,
  angle_deg: 3.2,
  lam: 1.1,
};

const itemB: ReviewQueueItem = {
  subject: '0002',
  series: 'low',
  frame: 'f2.jpg',
  vertebra: 'L4',
  record_type: 'missing',
  review_state: 'draft',
  source: 'human',
  ai: false,
  missing_reason: 'occluded',
  note: '与 L3 重叠',
};

function queueResponse(
  overrides: Partial<ReviewQueueResponse>,
): ReviewQueueResponse {
  return {
    subject: '0001',
    count: 1,
    offset: 0,
    total: 1,
    truncated: false,
    counts,
    items: [itemA],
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

describe('ReviewQueueDialog pagination/filter props', () => {
  it('queries globally, loads more with offset, filters by series and shows notes', async () => {
    const urls: string[] = [];
    const fetchMock = vi.fn(async (url: string) => {
      urls.push(url);
      if (url.includes('series=high')) {
        return mockResponse(queueResponse({ total: 1, items: [itemA] }));
      }
      if (url.includes('offset=1')) {
        return mockResponse(
          queueResponse({ offset: 1, total: 2, truncated: false, items: [itemB] }),
        );
      }
      return mockResponse(
        queueResponse({ offset: 0, total: 2, truncated: true, items: [itemA] }),
      );
    });
    vi.stubGlobal('fetch', fetchMock);

    const onJump = vi.fn();
    const onChanged = vi.fn();
    const onNotify = vi.fn();
    const { unmount } = render(
      <ReviewQueueDialog
        subject="0001"
        subjects={['0001', '0002']}
        seriesList={[{ name: 'high', count: 1 }]}
        onClose={() => undefined}
        onJump={onJump}
        onChanged={onChanged}
        onNotify={onNotify}
      />,
    );
    await flush();
    expect(urls[0]).toBe('/api/review/queue?limit=100');
    expect(document.body.textContent).toContain('共 2 条 · 已载入 1 条');

    click(findButtonContaining('加载更多'));
    await flush();
    expect(urls.some((url) => url.includes('offset=1'))).toBe(true);
    const note = document.querySelector<HTMLElement>('.queue-note');
    expect(note?.textContent).toContain('与 L3 重叠');
    expect(note?.tabIndex).toBe(0);

    const seriesTrigger = document.querySelector<HTMLButtonElement>(
      'button[aria-label="按序列筛选待复核草稿"]',
    );
    click(seriesTrigger);
    const option = Array.from(document.querySelectorAll<HTMLElement>('[role="option"]')).find(
      (element) => element.textContent?.trim() === 'high',
    );
    click(option ?? null);
    await flush();
    expect(urls.some((url) => url.includes('series=high'))).toBe(true);
    unmount();
  });
});

describe('ReviewQueueDialog blind repeat isolation', () => {
  it('queries the active repeat and sends item.subject + repeat on accept/reject', async () => {
    const calls: Array<{ url: string; body?: Record<string, unknown> }> = [];
    const fetchMock = vi.fn(async (url: string, init?: RequestInit) => {
      const body =
        init?.body && typeof init.body === 'string'
          ? (JSON.parse(init.body) as Record<string, unknown>)
          : undefined;
      calls.push({ url, body });
      if (url.includes('/review/queue')) {
        return mockResponse(queueResponse({ subject: '0001', items: [itemA] }));
      }
      return mockResponse({ ok: true });
    });
    vi.stubGlobal('fetch', fetchMock);

    const onJump = vi.fn();
    const onNotify = vi.fn();
    const { unmount } = render(
      <ReviewQueueDialog
        subject="0001"
        subjects={['0001', '0002']}
        seriesList={[{ name: 'high', count: 1 }]}
        repeatActive="R1"
        onClose={() => undefined}
        onJump={onJump}
        onChanged={() => undefined}
        onNotify={onNotify}
      />,
    );
    await flush();
    expect(calls[0].url).toContain('subject=0001');
    expect(calls[0].url).toContain('repeat=R1');
    expect(document.body.textContent).toContain('仅显示该副本草稿');

    click(findButton('接受'));
    await flush();
    const confirm = calls.find((call) => call.url === '/api/measurements/confirm');
    expect(confirm?.body).toMatchObject({
      subject: '0001',
      series: 'high',
      frame: 'f1.jpg',
      vertebrae: ['L3'],
      repeat: 'R1',
    });

    click(findButton('拒绝'));
    expect(document.body.textContent).toContain('拒绝 L3 草稿？');
    click(findButton('拒绝并删除'));
    await flush();
    const del = calls.find((call) => call.url === '/api/measurements/delete');
    expect(del?.body).toMatchObject({
      subject: '0001',
      series: 'high',
      frame: 'f1.jpg',
      vertebra: 'L3',
      repeat: 'R1',
    });
    expect(onNotify).toHaveBeenCalledWith(expect.stringContaining('拒绝'), 'success');

    click(findButton('跳转'));
    expect(onJump).toHaveBeenCalledWith(itemA);
    unmount();
  });
});


describe('ReviewQueueDialog batch and keyboard workflows', () => {
  function requestUrl(input: RequestInfo | URL): string {
    return typeof input === 'string' ? input : input instanceof URL ? input.href : input.url;
  }

  it('batch accepts selected items with one refresh and one summary notification', async () => {
    const calls: Array<{ url: string; body?: Record<string, unknown> }> = [];
    let queueCalls = 0;
    const fetchMock = vi.fn(async (input: RequestInfo | URL, init?: RequestInit) => {
      const url = requestUrl(input);
      const body =
        typeof init?.body === 'string'
          ? (JSON.parse(init.body) as Record<string, unknown>)
          : undefined;
      calls.push({ url, body });
      if (url.includes('/review/queue')) {
        queueCalls += 1;
        return mockResponse(
          queueResponse({
            total: 2,
            items: queueCalls === 1 ? [itemA, itemB] : [],
          }),
        );
      }
      return mockResponse({ ok: true });
    });
    vi.stubGlobal('fetch', fetchMock);

    const onChanged = vi.fn();
    const onNotify = vi.fn();
    const { unmount } = render(
      <ReviewQueueDialog
        subject="0001"
        subjects={['0001', '0002']}
        onClose={() => undefined}
        onJump={() => undefined}
        onChanged={onChanged}
        onNotify={onNotify}
      />,
    );
    await flush();
    expect(document.body.textContent).toContain('已选 0 条');

    click(document.querySelector<HTMLInputElement>('input[aria-label="选择 f1.jpg L3 measurement"]'));
    click(document.querySelector<HTMLInputElement>('input[aria-label="选择 f2.jpg L4 missing"]'));
    expect(document.body.textContent).toContain('已选 2 条');
    expect(findButton('接受所选 (2)')?.disabled).toBe(false);

    click(findButton('接受所选 (2)'));
    await flush(4);

    const confirms = calls.filter((call) => call.url === '/api/measurements/confirm');
    expect(confirms).toHaveLength(2);
    expect(confirms[0].body).toMatchObject({
      subject: '0001',
      series: 'high',
      frame: 'f1.jpg',
      vertebrae: ['L3'],
    });
    expect(confirms[1].body).toMatchObject({
      subject: '0002',
      series: 'low',
      frame: 'f2.jpg',
      vertebrae: ['L4'],
    });
    expect(onChanged).toHaveBeenCalledTimes(1);
    expect(onNotify).toHaveBeenCalledTimes(1);
    expect(onNotify).toHaveBeenCalledWith('已接受 2 条草稿', 'success');
    const refresh = calls.filter((call) => call.url.includes('/review/queue'));
    expect(refresh).toHaveLength(2);
    expect(document.body.textContent).toContain('已选 0 条');
    unmount();
  });

  it('batch rejects only after confirmation and keeps failed items selected', async () => {
    const calls: Array<{ url: string; body?: Record<string, unknown> }> = [];
    const fetchMock = vi.fn(async (input: RequestInfo | URL, init?: RequestInit) => {
      const url = requestUrl(input);
      const body =
        typeof init?.body === 'string'
          ? (JSON.parse(init.body) as Record<string, unknown>)
          : undefined;
      calls.push({ url, body });
      if (url.includes('/review/queue')) {
        return mockResponse(queueResponse({ total: 2, items: [itemA, itemB] }));
      }
      if (url === '/api/measurements/delete' && body?.frame === 'f1.jpg') {
        return mockResponse({ error: '文件被占用' }, 500);
      }
      return mockResponse({ ok: true });
    });
    vi.stubGlobal('fetch', fetchMock);

    const onChanged = vi.fn();
    const onNotify = vi.fn();
    const { unmount } = render(
      <ReviewQueueDialog
        subject="0001"
        subjects={['0001', '0002']}
        onClose={() => undefined}
        onJump={() => undefined}
        onChanged={onChanged}
        onNotify={onNotify}
      />,
    );
    await flush();
    click(document.querySelector<HTMLInputElement>('input[aria-label="选择 f1.jpg L3 measurement"]'));
    click(document.querySelector<HTMLInputElement>('input[aria-label="选择 f2.jpg L4 missing"]'));

    click(findButton('拒绝所选 (2)'));
    expect(document.body.textContent).toContain('拒绝所选 2 条草稿？');
    expect(document.body.textContent).toContain('不影响已确认记录，可用撤销恢复');
    expect(calls.some((call) => call.url === '/api/measurements/delete')).toBe(false);

    click(findButton('拒绝并删除'));
    await flush(4);

    const deletes = calls.filter((call) => call.url === '/api/measurements/delete');
    expect(deletes).toHaveLength(2);
    expect(deletes[0].body).toMatchObject({
      subject: '0001',
      series: 'high',
      frame: 'f1.jpg',
      vertebra: 'L3',
    });
    expect(deletes[1].body).toMatchObject({
      subject: '0002',
      series: 'low',
      frame: 'f2.jpg',
      vertebra: 'L4',
    });
    expect(onChanged).toHaveBeenCalledTimes(1);
    expect(onNotify).toHaveBeenCalledWith(
      '已拒绝 1 条草稿，失败 1 条：文件被占用',
      'error',
    );
    const failedCheckbox = document.querySelector<HTMLInputElement>(
      'input[aria-label="选择 f1.jpg L3 measurement"]',
    );
    const succeededCheckbox = document.querySelector<HTMLInputElement>(
      'input[aria-label="选择 f2.jpg L4 missing"]',
    );
    expect(failedCheckbox?.checked).toBe(true);
    expect(succeededCheckbox?.checked).toBe(false);
    unmount();
  });

  it('preserves loaded page size and scroll position when refreshing after an action', async () => {
    const allItems: ReviewQueueItem[] = Array.from({ length: 101 }, (_, index) => ({
      ...itemA,
      frame: `f${String(index + 1).padStart(3, '0')}.jpg`,
    }));
    const calls: Array<{ url: string; body?: Record<string, unknown> }> = [];
    const fetchMock = vi.fn(async (input: RequestInfo | URL, init?: RequestInit) => {
      const url = requestUrl(input);
      const body =
        typeof init?.body === 'string'
          ? (JSON.parse(init.body) as Record<string, unknown>)
          : undefined;
      calls.push({ url, body });
      if (url.includes('/review/queue')) {
        if (url.includes('offset=100')) {
          return mockResponse(
            queueResponse({ total: 101, offset: 100, items: allItems.slice(100) }),
          );
        }
        if (url.includes('limit=101')) {
          return mockResponse(queueResponse({ total: 101, items: allItems }));
        }
        return mockResponse(
          queueResponse({ total: 101, items: allItems.slice(0, 100) }),
        );
      }
      return mockResponse({ ok: true });
    });
    vi.stubGlobal('fetch', fetchMock);

    const { unmount } = render(
      <ReviewQueueDialog
        subject="0001"
        onClose={() => undefined}
        onJump={() => undefined}
        onChanged={() => undefined}
        onNotify={() => undefined}
      />,
    );
    await flush();
    click(findButtonContaining('加载更多'));
    await flush();
    const wrap = document.querySelector<HTMLDivElement>('.review-queue-wrap');
    expect(wrap).not.toBeNull();
    wrap!.scrollTop = 240;

    click(findButton('接受'));
    await flush(5);

    expect(calls.some((call) => call.url.includes('limit=101'))).toBe(true);
    expect(wrap!.scrollTop).toBe(240);
    unmount();
  });

  it('supports J/K navigation, Enter jump, A accept, and R/Delete reject with dropdown guard', async () => {
    const calls: Array<{ url: string; body?: Record<string, unknown> }> = [];
    const fetchMock = vi.fn(async (input: RequestInfo | URL, init?: RequestInit) => {
      const url = requestUrl(input);
      const body =
        typeof init?.body === 'string'
          ? (JSON.parse(init.body) as Record<string, unknown>)
          : undefined;
      calls.push({ url, body });
      if (url.includes('/review/queue')) {
        return mockResponse(queueResponse({ total: 2, items: [itemA, itemB] }));
      }
      return mockResponse({ ok: true });
    });
    vi.stubGlobal('fetch', fetchMock);

    const onJump = vi.fn();
    const onClose = vi.fn();
    const onChanged = vi.fn();
    const onNotify = vi.fn();
    const { unmount } = render(
      <ReviewQueueDialog
        subject="0001"
        subjects={['0001', '0002']}
        onClose={onClose}
        onJump={onJump}
        onChanged={onChanged}
        onNotify={onNotify}
      />,
    );
    await flush();

    const trigger = document.querySelector<HTMLButtonElement>(
      'button[aria-label="按对象筛选待复核草稿"]',
    );
    trigger?.focus();
    click(trigger);
    expect(trigger?.getAttribute('aria-expanded')).toBe('true');
    pressKey('j', trigger ?? document.body);
    expect(document.querySelector('tr.is-active')?.textContent).toContain('f1.jpg');
    click(trigger);
    expect(trigger?.getAttribute('aria-expanded')).toBe('false');
    trigger?.focus();
    pressKey('j', trigger ?? document.body);
    expect(document.querySelector('tr.is-active')?.textContent).toContain('f2.jpg');
    pressKey('k', trigger ?? document.body);
    expect(document.querySelector('tr.is-active')?.textContent).toContain('f1.jpg');

    if (document.activeElement instanceof HTMLElement) document.activeElement.blur();

    pressKey('j');
    expect(document.querySelector('tr.is-active')?.textContent).toContain('f2.jpg');
    expect(document.querySelector('tr.is-active')?.getAttribute('aria-selected')).toBe('true');
    expect(document.querySelector('tr.is-active')?.getAttribute('data-active')).toBe('true');
    pressKey('k');
    expect(document.querySelector('tr.is-active')?.textContent).toContain('f1.jpg');

    pressKey('Enter');
    expect(onJump).toHaveBeenCalledWith(itemA);
    expect(onClose).toHaveBeenCalled();

    pressKey('a');
    await flush(4);
    const confirm = calls.find((call) => call.url === '/api/measurements/confirm');
    expect(confirm?.body).toMatchObject({
      subject: '0001',
      series: 'high',
      frame: 'f1.jpg',
      vertebrae: ['L3'],
    });

    pressKey('r');
    expect(document.body.textContent).toContain('拒绝 L3 草稿？');
    const confirmCount = calls.filter((call) => call.url === '/api/measurements/confirm').length;
    pressKey('a');
    await flush();
    expect(calls.filter((call) => call.url === '/api/measurements/confirm').length).toBe(confirmCount);
    click(findButton('取消'));

    pressKey('Delete');
    expect(document.body.textContent).toContain('拒绝 L3 草稿？');
    click(findButton('拒绝并删除'));
    await flush(4);
    const del = calls.find((call) => call.url === '/api/measurements/delete');
    expect(del?.body).toMatchObject({
      subject: '0001',
      series: 'high',
      frame: 'f1.jpg',
      vertebra: 'L3',
    });
    expect(onChanged).toHaveBeenCalled();
    expect(onNotify).toHaveBeenCalled();
    unmount();
  });
});
