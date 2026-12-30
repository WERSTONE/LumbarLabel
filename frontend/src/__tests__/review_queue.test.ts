import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { initializeApiConfig } from '../api/client';
import { fetchReviewQueue } from '../api/client';

vi.mock('@tauri-apps/api/core', () => ({
  invoke: vi.fn(),
}));

function mockResponse(body: unknown) {
  return {
    ok: true,
    status: 200,
    statusText: 'OK',
    text: async () => JSON.stringify(body),
  } as unknown as Response;
}

const EMPTY_QUEUE = {
  subject: '0001',
  count: 0,
  offset: 0,
  total: 0,
  truncated: false,
  counts: {
    all: 0,
    ai_drafts: 0,
    manual_drafts: 0,
    missing_drafts: 0,
    frames: 0,
  },
  items: [],
};

beforeEach(async () => {
  delete (window as unknown as Record<string, unknown>).__TAURI_INTERNALS__;
  delete (window as unknown as Record<string, unknown>).__TAURI__;
  await initializeApiConfig();
});

afterEach(async () => {
  vi.unstubAllGlobals();
  delete (window as unknown as Record<string, unknown>).__TAURI_INTERNALS__;
  delete (window as unknown as Record<string, unknown>).__TAURI__;
  await initializeApiConfig();
});

describe('fetchReviewQueue', () => {
  it('builds explicit/default/global/repeat/series/offset query strings', async () => {
    const fetchMock = vi.fn(async (_url: string) => mockResponse(EMPTY_QUEUE));
    vi.stubGlobal('fetch', fetchMock);

    await expect(fetchReviewQueue({ subject: '0001', limit: 25 })).resolves.toEqual(EMPTY_QUEUE);
    expect(fetchMock.mock.calls[0][0]).toBe('/api/review/queue?subject=0001&limit=25');

    await expect(fetchReviewQueue({ subject: '0001' })).resolves.toEqual(EMPTY_QUEUE);
    expect(fetchMock.mock.calls[1][0]).toBe('/api/review/queue?subject=0001&limit=500');

    await fetchReviewQueue({ limit: 100 });
    expect(fetchMock.mock.calls[2][0]).toBe('/api/review/queue?limit=100');

    await fetchReviewQueue({
      subject: '0001',
      repeat: 'R1',
      series: 'high',
      limit: 100,
      offset: 100,
    });
    expect(fetchMock.mock.calls[3][0]).toBe(
      '/api/review/queue?subject=0001&repeat=R1&series=high&limit=100&offset=100',
    );
  });
});
