import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { invoke } from '@tauri-apps/api/core';
import {
  ApiError,
  apiUrl,
  batchApplyMeasurements,
  buildAgentPreviewUrl,
  buildImageUrl,
  cancelAgentJob,
  carryPreviousFrame,
  clearMissing,
  confirmMeasurements,
  createTemplate,
  deleteBranch,
  deleteMeasurement,
  deleteRepeat,
  deleteTemplate,
  downloadExport,
  errorMessage,
  exportUrl,
  fetchAgentConfig,
  fetchAgentJob,
  fetchAgentJobs,
  fetchBranches,
  fetchContext,
  fetchExportSummary,
  fetchFrames,
  fetchGuidanceSuggestion,
  fetchHistory,
  getApiBase,
  getApiConfigError,
  getApiToken,
  hasApiToken,
  initializeApiConfig,
  fetchQc,
  fetchRepeatAggregate,
  fetchRepeatCompare,
  fetchRepeats,
  fetchSubjects,
  markMissing,
  pauseAgentJob,
  redoHistory,
  resumeAgentJob,
  safeErrorMessage,
  saveBranch,
  saveMeasurement,
  startAgentJob,
  testAgentConnection,
  trySelectTemplate,
  undoHistory,
  updateAgentConfig,
} from '../api/client';

vi.mock('@tauri-apps/api/core', () => ({
  invoke: vi.fn(),
}));

function mockResponse(body: unknown, init: { ok?: boolean; status?: number; statusText?: string } = {}) {
  const text = typeof body === 'string' ? body : JSON.stringify(body);
  return {
    ok: init.ok ?? true,
    status: init.status ?? 200,
    statusText: init.statusText ?? 'OK',
    text: async () => text,
  } as unknown as Response;
}

beforeEach(async () => {
  vi.mocked(invoke).mockReset();
  delete (window as unknown as Record<string, unknown>).__TAURI_INTERNALS__;
  delete (window as unknown as Record<string, unknown>).__TAURI__;
  await initializeApiConfig();
});

afterEach(async () => {
  vi.unstubAllGlobals();
  vi.mocked(invoke).mockReset();
  delete (window as unknown as Record<string, unknown>).__TAURI_INTERNALS__;
  delete (window as unknown as Record<string, unknown>).__TAURI__;
  await initializeApiConfig();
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
    expect(fetchMock).toHaveBeenCalledWith(
      '/api/subjects',
      expect.objectContaining({ signal: expect.any(AbortSignal) }),
    );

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

  it('maps network errors to a friendly ApiError with the current relative base', async () => {
    vi.stubGlobal('fetch', vi.fn(async () => { throw new TypeError('Failed to fetch'); }));
    try {
      await fetchSubjects();
      throw new Error('expected rejection');
    } catch (error) {
      expect(error).toBeInstanceOf(ApiError);
      const apiError = error as ApiError;
      expect(apiError.status).toBe(0);
      expect(apiError.message).toBe('无法连接本地 API 服务，请确认服务已启动。');
      expect(apiError.message).not.toContain('8765');
      expect(errorMessage(apiError)).toContain('无法连接本地 API 服务');
    }
  });

  it('shows the actual API host for absolute Tauri bases on network failures and downloads', async () => {
    (window as unknown as Record<string, unknown>).__TAURI_INTERNALS__ = {};
    vi.mocked(invoke).mockResolvedValueOnce({
      api_base: 'http://127.0.0.1:43210/api',
      token: null,
    });
    await initializeApiConfig();
    vi.stubGlobal('fetch', vi.fn(async () => { throw new TypeError('Failed to fetch'); }));
    await expect(fetchSubjects()).rejects.toMatchObject({
      status: 0,
      message: '无法连接本地 API 服务（127.0.0.1:43210），请确认服务已启动。',
    });
    await expect(downloadExport('0001', 'csv')).rejects.toMatchObject({
      status: 0,
      message: expect.stringContaining('127.0.0.1:43210'),
    });
    try {
      await downloadExport('0001', 'csv');
    } catch (error) {
      expect((error as ApiError).message).toContain('无法连接本地 API 服务');
      expect((error as ApiError).message).toContain('无法导出结果');
      expect((error as ApiError).message).not.toContain('8765');
    }
  });

  it('translates raw WinError and Errno messages while preserving status mappings', () => {
    expect(
      errorMessage(new Error('[WinError 183] 当文件已存在时，无法创建该文件。')),
    ).toContain('目标文件已存在');
    expect(errorMessage(new Error('[WinError 183] Please check'))).not.toContain('WinError');
    const errno = new ApiError(500, '[Errno 10061] No connection could be made because the target machine actively refused it', '');
    expect(safeErrorMessage(errno)).toContain('无法连接本地 API 服务');
    expect(safeErrorMessage(errno)).not.toContain('Errno');
    expect(safeErrorMessage(new ApiError(500, '[WinError 5] Access is denied', ''))).toContain(
      '没有访问权限',
    );
    expect(safeErrorMessage(new ApiError(409, '文件已被外部修改', 'stale'))).toContain(
      '外部修改',
    );
    expect(safeErrorMessage(new ApiError(400, 'bad request'))).toBe(
      '请求参数无效：bad request',
    );
    expect(safeErrorMessage(new ApiError(404, 'not found'))).toBe(
      '目标不存在：not found',
    );
    const winErrno = new ApiError(400, '[WinError 32] file in use', '');
    expect(safeErrorMessage(winErrno)).toContain('请求参数无效');
    expect(safeErrorMessage(winErrno)).toContain('文件正被其他程序占用');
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

describe('phase 2 API surface', () => {
  it('forwards repeat parameters on image/context and mutation bodies', async () => {
    const url = buildImageUrl({
      subject: '0001',
      series: 'low',
      frame: 'f1.jpg',
      repeat: 'R2',
    });
    expect(new URLSearchParams(url.split('?')[1]).get('repeat')).toBe('R2');
    const ctxUrl = apiUrl('/context', {
      subject: '0001',
      series: 'low',
      frame: 'f1.jpg',
      repeat: 'R2',
    });
    expect(ctxUrl).toContain('repeat=R2');

    const fetchMock = vi.fn(async () => mockResponse({ ok: true }));
    vi.stubGlobal('fetch', fetchMock);
    await markMissing({
      subject: '0001',
      series: 'low',
      frame: 'f1.jpg',
      vertebra: 'L3',
      position: 'measured',
      direction: 'missing',
      reason: 'occluded',
      repeat: 'R2',
    });
    let [, init] = fetchMock.mock.calls[0] as unknown as [string, RequestInit];
    expect(JSON.parse(String(init.body))).toMatchObject({
      position: 'measured',
      direction: 'missing',
      repeat: 'R2',
    });

    await clearMissing({ subject: '0001', series: 'low', frame: 'f1.jpg', vertebra: 'L3', repeat: 'R2' });
    expect((fetchMock.mock.calls[1] as unknown as [string])[0]).toBe('/api/missing/clear');

    await createTemplate({
      subject: '0001',
      series: 'low',
      frame: 'f1.jpg',
      vertebra: 'L3',
      contour: [[0, 0], [1, 0], [1, 1]],
      arc_indices: [0, 1],
      long_arc: false,
      sign: 1,
    });
    expect((fetchMock.mock.calls[2] as unknown as [string])[0]).toBe('/api/templates');
    [, init] = fetchMock.mock.calls[2] as unknown as [string, RequestInit];
    expect(JSON.parse(String(init.body)).arc_indices).toEqual([0, 1]);

    await deleteTemplate({ subject: '0001', vertebra: 'L3', source_image: 'low/f1.jpg' });
    expect((fetchMock.mock.calls[3] as unknown as [string])[0]).toBe('/api/templates/delete');
  });

  it('builds batch, carry, branches, QC and repeat endpoint URLs', async () => {
    const fetchMock = vi.fn(async () => mockResponse({ ok: true }));
    vi.stubGlobal('fetch', fetchMock);
    await batchApplyMeasurements({
      subject: '0001',
      series: 'low',
      frame: 'f1.jpg',
      vertebra: 'L3',
      count: 5,
    });
    expect((fetchMock.mock.calls[0] as unknown as [string])[0]).toBe('/api/measurements/batch_apply');
    await carryPreviousFrame({ subject: '0001', series: 'low', frame: 'f1.jpg' });
    expect((fetchMock.mock.calls[1] as unknown as [string])[0]).toBe('/api/measurements/carry');

    await fetchBranches({ subject: '0001', series: 'low' });
    expect((fetchMock.mock.calls[2] as unknown as [string])[0]).toContain('/api/branches?');
    await saveBranch({
      subject: '0001',
      series: 'low',
      action: 'flexion',
      phase: 'outbound',
      start: 'f1',
      end: 'f5',
    });
    expect((fetchMock.mock.calls[3] as unknown as [string])[0]).toBe('/api/branches');
    await deleteBranch({ subject: '0001', series: 'low', index: 0 });
    expect((fetchMock.mock.calls[4] as unknown as [string])[0]).toBe('/api/branches/delete');

    await fetchQc({ subject: '0001', limit: 50 });
    const qcUrl = (fetchMock.mock.calls[5] as unknown as [string])[0];
    expect(qcUrl).toContain('/api/qc?');
    expect(qcUrl).toContain('limit=50');

    await fetchRepeats({ subject: '0001', series: 'low', frame: 'f1.jpg' });
    expect((fetchMock.mock.calls[6] as unknown as [string])[0]).toContain('/api/repeats?');
    await fetchRepeatCompare({ subject: '0001', series: 'low', frame: 'f1.jpg', repeat: 'R2' });
    expect((fetchMock.mock.calls[7] as unknown as [string])[0]).toContain('/api/repeats/compare?');
    await fetchRepeatAggregate('0001');
    expect((fetchMock.mock.calls[8] as unknown as [string])[0]).toContain('/api/repeats/aggregate?subject=0001');

    await deleteRepeat({ subject: '0001', repeat: 'R2' });
    expect((fetchMock.mock.calls[9] as unknown as [string])[0]).toBe('/api/repeats/delete');
    const [, repeatDeleteInit] = fetchMock.mock.calls[9] as unknown as [string, RequestInit];
    expect(JSON.parse(String(repeatDeleteInit.body))).toEqual({
      subject: '0001',
      repeat: 'R2',
    });

    await fetchFrames({ subject: '0001', series: 'low', repeat: 'R2' });
    expect((fetchMock.mock.calls[10] as unknown as [string])[0]).toContain('repeat=R2');
    await fetchExportSummary('0001');
    expect((fetchMock.mock.calls[11] as unknown as [string])[0]).toBe(
      '/api/export/summary?subject=0001',
    );
    await fetchGuidanceSuggestion({
      subject: '0001',
      series: 'low',
      frame: 'f1.jpg',
      vertebra: 'L2',
      transform: { cx: 10, cy: 20, lam: 1, phi_deg: 0 },
      template_version: 1,
      template_source: 'high/R01.jpg',
    });
    expect((fetchMock.mock.calls[12] as unknown as [string])[0]).toBe(
      '/api/guidance/suggest',
    );
    const [, guidanceInit] = fetchMock.mock.calls[12] as unknown as [
      string,
      RequestInit,
    ];
    expect(JSON.parse(String(guidanceInit.body))).toMatchObject({
      vertebra: 'L2',
      template_version: 1,
      template_source: 'high/R01.jpg',
    });
  });

  it('builds history endpoints and forwards delete overwrite flag', async () => {
    const fetchMock = vi.fn(async () => mockResponse({ ok: true }));
    vi.stubGlobal('fetch', fetchMock);
    await fetchHistory('0001');
    expect((fetchMock.mock.calls[0] as unknown as [string])[0]).toBe(
      '/api/history?subject=0001',
    );
    await undoHistory('0001');
    expect((fetchMock.mock.calls[1] as unknown as [string])[0]).toBe('/api/history/undo');
    const [, undoInit] = fetchMock.mock.calls[1] as unknown as [string, RequestInit];
    expect(JSON.parse(String(undoInit.body))).toEqual({ subject: '0001' });
    await redoHistory('0001');
    expect((fetchMock.mock.calls[2] as unknown as [string])[0]).toBe('/api/history/redo');
    await deleteMeasurement({
      subject: '0001',
      series: 'low',
      frame: 'f1.jpg',
      vertebra: 'L3',
      overwrite_confirmed: true,
    });
    const [, deleteInit] = fetchMock.mock.calls[3] as unknown as [string, RequestInit];
    expect(JSON.parse(String(deleteInit.body))).toMatchObject({
      vertebra: 'L3',
      overwrite_confirmed: true,
    });
  });

  it('parses RFC 5987 filename* for non-ASCII subjects and keeps confirmed_only', async () => {
    const blob = new Blob(['zip-bytes'], { type: 'application/zip' });
    vi.stubGlobal(
      'fetch',
      vi.fn(async () =>
        ({
          ok: true,
          status: 200,
          statusText: 'OK',
          headers: {
            get: (name: string) =>
              name.toLowerCase() === 'content-disposition'
                ? "attachment; filename=\"_export.zip\"; filename*=UTF-8''%E9%AB%98%E5%89%82%E9%87%8F%E5%AF%B9%E8%B1%A1_confirmed_all.zip"
                : null,
          },
          blob: async () => blob,
          text: async () => '',
        }) as unknown as Response,
      ),
    );
    const result = await downloadExport('高剂量对象', 'all', true);
    expect(result.filename).toBe('高剂量对象_confirmed_all.zip');
    expect(result.blob).toBe(blob);
  });

  it('distinguishes external-modification 409 from confirmed conflicts', () => {
    const external = new ApiError(409, '标注文件已被外部修改，无法撤销/重做', '外部修改');
    expect(safeErrorMessage(external)).toContain('外部修改');
    const confirmed = new ApiError(409, 'refusing to overwrite confirmed annotation', 'pass overwrite_confirmed=true');
    expect(safeErrorMessage(confirmed)).toContain('已确认');
  });

  it('builds export download URLs and parses filename', async () => {
    expect(exportUrl('0001', 'all')).toBe('/api/export?subject=0001&format=all');
    const confirmedUrl = exportUrl('0001', 'csv', true);
    const confirmedParams = new URL(confirmedUrl, 'http://localhost').searchParams;
    expect(confirmedParams.get('format')).toBe('csv');
    expect(confirmedParams.get('confirmed_only')).toBe('1');
    expect(new URL(exportUrl('0001', 'csv', false), 'http://localhost').searchParams.has('confirmed_only')).toBe(false);
    const blob = new Blob(['zip-bytes'], { type: 'application/zip' });
    vi.stubGlobal(
      'fetch',
      vi.fn(async () =>
        ({
          ok: true,
          status: 200,
          statusText: 'OK',
          headers: {
            get: (name: string) =>
              name.toLowerCase() === 'content-disposition'
                ? 'attachment; filename="0001_export.zip"'
                : null,
          },
          blob: async () => blob,
          text: async () => '',
        }) as unknown as Response,
      ),
    );
    const result = await downloadExport('0001', 'csv');
    expect(result.filename).toBe('0001_measurements.csv.zip');
    expect(result.blob).toBe(blob);
  });
});


describe('phase 3 API config bootstrap and auth', () => {
  it('uses browser-relative /api without token when not in Tauri', async () => {
    await initializeApiConfig();
    expect(getApiBase()).toBe('/api');
    expect(getApiToken()).toBeNull();
    expect(hasApiToken()).toBe(false);
    expect(getApiConfigError()).toBeNull();
    expect(invoke).not.toHaveBeenCalled();

    const fetchMock = vi.fn(async () => mockResponse({ subjects: [] }));
    vi.stubGlobal('fetch', fetchMock);
    await fetchSubjects();
    expect(fetchMock).toHaveBeenCalledWith(
      '/api/subjects',
      expect.objectContaining({ signal: expect.any(AbortSignal) }),
    );
    expect(apiUrl('/image', { subject: 'a' })).toBe('/api/image?subject=a');
    expect(apiUrl('context', { subject: 's' })).toBe('/api/context?subject=s');
  });

  it('reads Tauri get_api_config before requests and applies header + query token', async () => {
    (window as unknown as Record<string, unknown>).__TAURI_INTERNALS__ = {};
    vi.mocked(invoke).mockResolvedValueOnce({
      api_base: 'http://127.0.0.1:43210/api/',
      token: 'tok-abc-123',
    });
    await initializeApiConfig();
    expect(invoke).toHaveBeenCalledWith('get_api_config');
    expect(getApiBase()).toBe('http://127.0.0.1:43210/api');
    expect(getApiToken()).toBe('tok-abc-123');
    expect(hasApiToken()).toBe(true);
    expect(getApiConfigError()).toBeNull();

    const fetchMock = vi.fn(async () => mockResponse({ subjects: [] }));
    vi.stubGlobal('fetch', fetchMock);
    await fetchSubjects();
    const [firstUrl, firstInit] = fetchMock.mock.calls[0] as unknown as [
      string,
      RequestInit,
    ];
    expect(firstUrl).toBe('http://127.0.0.1:43210/api/subjects');
    expect(new Headers(firstInit.headers).get('X-LumbarLabel-Token')).toBe('tok-abc-123');

    fetchMock.mockResolvedValueOnce(mockResponse({ ok: true }));
    await saveMeasurement({
      subject: '0001',
      series: 'low',
      frame: 'f1.jpg',
      vertebra: 'L3',
      transform: { cx: 0, cy: 0, lam: 1, phi_deg: 0 },
      review_state: 'draft',
    });
    const [, saveInit] = fetchMock.mock.calls[1] as unknown as [string, RequestInit];
    const saveHeaders = new Headers(saveInit.headers);
    expect(saveHeaders.get('Content-Type')).toBe('application/json');
    expect(saveHeaders.get('X-LumbarLabel-Token')).toBe('tok-abc-123');

    const imageUrl = new URL(
      buildImageUrl({ subject: '0001', series: 'low', frame: 'f1.jpg' }),
    );
    expect(imageUrl.searchParams.get('token')).toBe('tok-abc-123');
    const exportLink = new URL(exportUrl('0001', 'all'));
    expect(exportLink.searchParams.get('token')).toBe('tok-abc-123');

    // fetchContext uses request header, not query token
    await fetchContext({ subject: '0001', series: 'low', frame: 'f1.jpg' });
    const [ctxUrl] = fetchMock.mock.calls[2] as unknown as [string];
    expect(ctxUrl).toContain('http://127.0.0.1:43210/api/context?');
    expect(ctxUrl).not.toContain('token=');
  });

  it('export download tries header auth first and falls back to query-token URL on 401', async () => {
    (window as unknown as Record<string, unknown>).__TAURI_INTERNALS__ = {};
    vi.mocked(invoke).mockResolvedValueOnce({
      api_base: 'http://127.0.0.1:43210/api',
      token: 'tok-export',
    });
    await initializeApiConfig();
    const blob = new Blob(['zip'], { type: 'application/zip' });
    const fetchMock = vi
      .fn()
      .mockResolvedValueOnce(
        mockResponse(
          { error: 'unauthorized', detail: 'missing token' },
          { ok: false, status: 401, statusText: 'Unauthorized' },
        ),
      )
      .mockResolvedValueOnce({
        ok: true,
        status: 200,
        statusText: 'OK',
        headers: { get: () => null },
        blob: async () => blob,
      });
    vi.stubGlobal('fetch', fetchMock);
    const result = await downloadExport('0001', 'csv', true);
    expect(fetchMock).toHaveBeenCalledTimes(2);
    const [headerUrl, headerInit] = fetchMock.mock.calls[0] as unknown as [
      string,
      RequestInit,
    ];
    expect(headerUrl).toBe(
      'http://127.0.0.1:43210/api/export?subject=0001&format=csv&confirmed_only=1',
    );
    expect(new Headers(headerInit.headers).get('X-LumbarLabel-Token')).toBe('tok-export');
    const [fallbackUrl] = fetchMock.mock.calls[1] as unknown as [string];
    expect(fallbackUrl).toContain('token=tok-export');
    expect(fallbackUrl).toContain('confirmed_only=1');
    expect(result.filename).toBe('0001_confirmed_measurements.csv.zip');
    expect(result.blob).toBe(blob);
  });

  it('falls back to default loopback base without token when get_api_config fails', async () => {
    (window as unknown as Record<string, unknown>).__TAURI_INTERNALS__ = {};
    vi.mocked(invoke).mockRejectedValueOnce(new Error('command get_api_config missing'));
    await initializeApiConfig();
    expect(getApiBase()).toBe('http://127.0.0.1:8765/api');
    expect(getApiToken()).toBeNull();
    expect(getApiConfigError()).toContain('command get_api_config missing');

    const fetchMock = vi.fn(async () => mockResponse({ subjects: [] }));
    vi.stubGlobal('fetch', fetchMock);
    await fetchSubjects();
    expect(fetchMock).toHaveBeenCalledWith(
      'http://127.0.0.1:8765/api/subjects',
      expect.objectContaining({ signal: expect.any(AbortSignal) }),
    );
  });

  it('times out get_api_config instead of hanging boot', async () => {
    (window as unknown as Record<string, unknown>).__TAURI_INTERNALS__ = {};
    vi.mocked(invoke).mockReturnValueOnce(new Promise(() => undefined));
    const started = Date.now();
    await initializeApiConfig({ timeoutMs: 20 });
    expect(Date.now() - started).toBeLessThan(1000);
    expect(getApiBase()).toBe('http://127.0.0.1:8765/api');
    expect(getApiToken()).toBeNull();
    expect(getApiConfigError()).toContain('超时');
  });

  it('maps 401 responses to a clear unauthorized ApiError', async () => {
    vi.stubGlobal(
      'fetch',
      vi.fn(async () =>
        mockResponse(
          { error: 'unauthorized', detail: 'bad token' },
          { ok: false, status: 401, statusText: 'Unauthorized' },
        ),
      ),
    );
    await expect(fetchSubjects()).rejects.toMatchObject({
      name: 'ApiError',
      status: 401,
      message: '未授权（401）：API token 缺失或无效。',
    });
  });

  it('passes repeat to batch_apply and carry bodies', async () => {
    const fetchMock = vi.fn(async () => mockResponse({ ok: true }));
    vi.stubGlobal('fetch', fetchMock);
    await batchApplyMeasurements({
      subject: '0001',
      series: 'low',
      frame: 'f1.jpg',
      vertebra: 'L3',
      count: 3,
      repeat: 'R2',
      all_templates: true,
    });
    const [, batchInit] = fetchMock.mock.calls[0] as unknown as [string, RequestInit];
    expect(JSON.parse(String(batchInit.body))).toMatchObject({
      vertebra: 'L3',
      count: 3,
      repeat: 'R2',
      all_templates: true,
    });
    await carryPreviousFrame({
      subject: '0001',
      series: 'low',
      frame: 'f1.jpg',
      repeat: 'R2',
    });
    const [, carryInit] = fetchMock.mock.calls[1] as unknown as [string, RequestInit];
    expect(JSON.parse(String(carryInit.body))).toMatchObject({
      frame: 'f1.jpg',
      repeat: 'R2',
    });
  });
});


describe('agent API surface', () => {
  it('calls agent config, jobs, cancel and preview endpoints', async () => {
    const fetchMock = vi.fn(async () => mockResponse({ ok: true }));
    vi.stubGlobal('fetch', fetchMock);

    await fetchAgentConfig();
    expect((fetchMock.mock.calls[0] as unknown as [string])[0]).toBe('/api/agent/config');

    await updateAgentConfig({ enabled: true, base_url: 'http://127.0.0.1:9/v1', model: 'm' });
    const [configUrl, configInit] = fetchMock.mock.calls[1] as unknown as [string, RequestInit];
    expect(configUrl).toBe('/api/agent/config');
    expect(configInit.method).toBe('POST');
    expect(JSON.parse(String(configInit.body))).toMatchObject({ enabled: true, model: 'm' });

    await testAgentConnection({ base_url: 'http://local/v1', model: 'm' });
    expect((fetchMock.mock.calls[2] as unknown as [string])[0]).toBe('/api/agent/test');

    await startAgentJob({
      subject: '0001',
      series: 'high',
      frame: 'R01.jpg',
      task: 'annotate_vertebra',
      vertebra: 'L3',
    });
    const [jobUrl, jobInit] = fetchMock.mock.calls[3] as unknown as [string, RequestInit];
    expect(jobUrl).toBe('/api/agent/jobs');
    expect(jobInit.method).toBe('POST');
    expect(JSON.parse(String(jobInit.body))).toMatchObject({
      task: 'annotate_vertebra',
      vertebra: 'L3',
    });

    await startAgentJob({
      subject: '0001',
      series: 'high',
      frame: 'R01.jpg',
      task: 'track_frames',
      frame_count: 5,
    });
    const [, trackInit] = fetchMock.mock.calls[4] as unknown as [string, RequestInit];
    expect(JSON.parse(String(trackInit.body))).toMatchObject({
      task: 'track_frames',
      frame_count: 5,
    });

    await fetchAgentJobs('0001', 5);
    expect((fetchMock.mock.calls[5] as unknown as [string])[0]).toBe('/api/agent/jobs?subject=0001&limit=5');

    await fetchAgentJob('agent_1', 4);
    expect((fetchMock.mock.calls[6] as unknown as [string])[0]).toBe('/api/agent/jobs/agent_1?after=4');

    await cancelAgentJob('agent_1');
    const [cancelUrl, cancelInit] = fetchMock.mock.calls[7] as unknown as [string, RequestInit];
    expect(cancelUrl).toBe('/api/agent/jobs/agent_1/cancel');
    expect(cancelInit.method).toBe('POST');

    await pauseAgentJob('agent_1');
    const [pauseUrl, pauseInit] = fetchMock.mock.calls[8] as unknown as [string, RequestInit];
    expect(pauseUrl).toBe('/api/agent/jobs/agent_1/pause');
    expect(pauseInit.method).toBe('POST');

    await resumeAgentJob('agent_1');
    const [resumeUrl, resumeInit] = fetchMock.mock.calls[9] as unknown as [string, RequestInit];
    expect(resumeUrl).toBe('/api/agent/jobs/agent_1/resume');
    expect(resumeInit.method).toBe('POST');

    const preview = buildAgentPreviewUrl('agent_1', 3);
    expect(preview).toBe('/api/agent/jobs/agent_1/preview?v=3');
  });
});
