import { afterEach, describe, expect, it, vi } from 'vitest';
import {
  ApiError,
  apiUrl,
  buildImageUrl,
  confirmMeasurements,
  deleteMeasurement,
  errorMessage,
  fetchSubjects,
  markMissing,
  saveMeasurement,
  trySelectTemplate,
} from './client';

function mockResponse(body: unknown, init: { ok?: boolean; status?: number; statusText?: string } = {}) {
  const text = typeof body === 'string' ? body : JSON.stringify(body);
  return {
    ok: init.ok ?? true,
    status: init.status ?? 200,
    statusText: init.statusText ?? 'OK',
    text: async () => text,
  } as unknown as Response;
}

afterEach(() => {
  vi.unstubAllGlobals();
});

describe('API URL helpers', () => {
  it('builds image URLs with query options and skips nullish values', () => {
    const url = buildImageUrl({
      subject: '0001',
      series: 'low dose',
      frame: 'D01 f0001.jpg',
      mode: 'raw',
      invert: true,
      enhance: false,
      nonce: 3,
    });
    expect(url.startsWith('/api/image?')).toBe(true);
    const params = new URLSearchParams(url.split('?')[1]);
    expect(params.get('subject')).toBe('0001');
    expect(params.get('series')).toBe('low dose');
    expect(params.get('frame')).toBe('D01 f0001.jpg');
    expect(params.get('mode')).toBe('raw');
    expect(params.get('invert')).toBe('1');
    expect(params.get('enhance')).toBe('0');
    expect(params.get('_')).toBe('3');

    const display = buildImageUrl({ subject: 'a', series: 'b', frame: 'c' });
    const displayParams = new URLSearchParams(display.split('?')[1]);
    expect(displayParams.get('mode')).toBe('display');
    expect(displayParams.get('invert')).toBe('0');
    expect(displayParams.get('enhance')).toBe('1');
    expect(displayParams.get('_')).toBeNull();
  });

  it('constructs paths with optional query parameters', () => {
    expect(apiUrl('/health')).toBe('/api/health');
    expect(apiUrl('context', { subject: 's', frame: 'f' })).toBe('/api/context?subject=s&frame=f');
    expect(apiUrl('/frames', { offset: 0, status: undefined })).toBe('/api/frames?offset=0');
  });
});

describe('API requests', () => {
  it('fetches subjects and sends JSON bodies for mutations', async () => {
    const fetchMock = vi.fn(async () => mockResponse({ subjects: [] }));
    vi.stubGlobal('fetch', fetchMock);
    await expect(fetchSubjects()).resolves.toEqual({ subjects: [] });
    expect(fetchMock).toHaveBeenCalledWith('/api/subjects', undefined);

    fetchMock.mockResolvedValueOnce(mockResponse({ ok: true }));
    const saveBody = {
      subject: '0001',
      series: 'low_dose',
      frame: 'f.jpg',
      vertebra: 'L3',
      transform: { cx: 10, cy: 20, lam: 1.2, phi_deg: 3 },
      sign: 1,
      template_version: 2,
      template_source: 'D01.jpg',
      review_state: 'draft' as const,
    };
    await saveMeasurement(saveBody);
    const [url, init] = fetchMock.mock.calls[1] as unknown as [string, RequestInit];
    expect(url).toBe('/api/measurements/save');
    expect(init.method).toBe('POST');
    expect(JSON.parse(String(init.body))).toEqual(saveBody);

    await confirmMeasurements({ subject: '0001', series: 'low_dose', frame: 'f.jpg', vertebrae: ['L3'] });
    expect((fetchMock.mock.calls[2] as unknown as [string])[0]).toBe('/api/measurements/confirm');

    await deleteMeasurement({ subject: '0001', series: 'low_dose', frame: 'f.jpg', vertebra: 'L3' });
    expect((fetchMock.mock.calls[3] as unknown as [string])[0]).toBe('/api/measurements/delete');

    await markMissing({
      subject: '0001',
      series: 'low_dose',
      frame: 'f.jpg',
      vertebra: 'L4',
      reason: 'occluded',
      note: '与 L3 重叠',
    });
    expect((fetchMock.mock.calls[4] as unknown as [string])[0]).toBe('/api/missing');
  });

  it('parses API errors into ApiError with detail', async () => {
    vi.stubGlobal(
      'fetch',
      vi.fn(async () => mockResponse({ error: '已确认标注不可覆盖', detail: 'use confirm' }, { ok: false, status: 409, statusText: 'Conflict' })),
    );
    await expect(
      saveMeasurement({
        subject: '0001',
        series: 'low_dose',
        frame: 'f.jpg',
        vertebra: 'L3',
        transform: { cx: 0, cy: 0, lam: 1, phi_deg: 0 },
        review_state: 'draft',
      }),
    ).rejects.toMatchObject({ name: 'ApiError', status: 409 });
    try {
      await fetchSubjects();
    } catch (error) {
      expect(error).toBeInstanceOf(ApiError);
      const apiError = error as ApiError;
      expect(apiError.status).toBe(409);
      expect(apiError.message).toBe('已确认标注不可覆盖：use confirm');
      expect(apiError.detail).toBe('use confirm');
    }
  });

  it('maps network errors to a friendly ApiError', async () => {
    vi.stubGlobal('fetch', vi.fn(async () => { throw new TypeError('Failed to fetch'); }));
    try {
      await fetchSubjects();
      throw new Error('expected rejection');
    } catch (error) {
      expect(error).toBeInstanceOf(ApiError);
      const apiError = error as ApiError;
      expect(apiError.status).toBe(0);
      expect(apiError.message).toContain('无法连接本地 API 服务');
      expect(errorMessage(apiError)).toContain('无法连接本地 API 服务');
    }
  });

  it('handles missing optional template-select endpoint without throwing', async () => {
    const fetchMock = vi.fn(async () => mockResponse({ error: 'not found' }, { ok: false, status: 404, statusText: 'Not Found' }));
    vi.stubGlobal('fetch', fetchMock);
    await expect(
      trySelectTemplate({
        subject: '0001',
        series: 'low_dose',
        frame: 'f.jpg',
        vertebra: 'L3',
        template_version: 2,
        template_source: 'D01.jpg',
      }),
    ).resolves.toBe(false);
    expect((fetchMock.mock.calls[0] as unknown as [string])[0]).toBe('/api/templates/select');

    vi.stubGlobal('fetch', vi.fn(async () => mockResponse({ ok: true })));
    await expect(
      trySelectTemplate({
        subject: '0001',
        series: 'low_dose',
        vertebra: 'L3',
        template_version: 2,
        template_source: 'D01.jpg',
      }),
    ).resolves.toBe(true);
  });

  it('returns undefined for 204 responses', async () => {
    vi.stubGlobal('fetch', vi.fn(async () => mockResponse('', { status: 204, statusText: 'No Content' })));
    await expect(deleteMeasurement({ subject: 'a', series: 'b', frame: 'c', vertebra: 'L3' })).resolves.toBeUndefined();
  });
});
