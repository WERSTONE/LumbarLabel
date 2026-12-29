import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { invoke } from '@tauri-apps/api/core';
import { downloadExport, exportUrl, initializeApiConfig } from './api/client';

vi.mock('@tauri-apps/api/core', () => ({
  invoke: vi.fn(),
}));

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

describe('confirmed-only export URLs', () => {
  it('adds confirmed_only=1 only when requested', () => {
    const confirmed = exportUrl('0001', 'csv', true);
    expect(confirmed).toContain('confirmed_only=1');
    const confirmedParams = new URL(confirmed, 'http://localhost').searchParams;
    expect(confirmedParams.get('subject')).toBe('0001');
    expect(confirmedParams.get('format')).toBe('csv');
    expect(confirmedParams.get('confirmed_only')).toBe('1');

    const defaultUrl = exportUrl('0001', 'all');
    expect(defaultUrl).not.toContain('confirmed_only');
    expect(new URL(defaultUrl, 'http://localhost').searchParams.has('confirmed_only')).toBe(
      false,
    );

    const explicitFalse = exportUrl('0001', 'csv', false);
    expect(explicitFalse).not.toContain('confirmed_only');
  });

  it('keeps confirmed_only on the auth fallback download URL', async () => {
    (window as unknown as Record<string, unknown>).__TAURI_INTERNALS__ = {};
    vi.mocked(invoke).mockResolvedValueOnce({
      api_base: 'http://127.0.0.1:43210/api',
      token: 'tok-confirm',
    });
    await initializeApiConfig();

    const blob = new Blob(['zip'], { type: 'application/zip' });
    const fetchMock = vi
      .fn()
      .mockResolvedValueOnce({
        ok: false,
        status: 401,
        statusText: 'Unauthorized',
        text: async () =>
          JSON.stringify({ error: 'unauthorized', detail: 'missing token' }),
      } as unknown as Response)
      .mockResolvedValueOnce({
        ok: true,
        status: 200,
        statusText: 'OK',
        headers: { get: () => null },
        blob: async () => blob,
      } as unknown as Response);
    vi.stubGlobal('fetch', fetchMock);

    const result = await downloadExport('0001', 'csv', true);
    expect(fetchMock).toHaveBeenCalledTimes(2);
    const headerUrl = fetchMock.mock.calls[0][0] as string;
    expect(headerUrl).toContain('confirmed_only=1');
    expect(headerUrl).not.toContain('token=');
    const fallbackUrl = fetchMock.mock.calls[1][0] as string;
    expect(fallbackUrl).toContain('confirmed_only=1');
    expect(fallbackUrl).toContain('token=tok-confirm');
    expect(result.filename).toBe('0001_confirmed_measurements.csv.zip');
    expect(result.blob).toBe(blob);
  });
});
