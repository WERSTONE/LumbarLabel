import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { initializeApiConfig } from './api/client';
import { ReviewQueueDialog } from './components/ReviewQueueDialog';
import type { ReviewQueueItem, ReviewQueueResponse } from './api/types';
import {
  click,
  findButton,
  findButtonContaining,
  flush,
  render,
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
