import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { invoke } from '@tauri-apps/api/core';
import {
  fetchTrackPreflight,
  initializeApiConfig,
  testAgentCapabilities,
} from './api/client';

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

const PREFLIGHT = {
  subject: '0001',
  series: '高剂量X线',
  frame: 'R01.jpg',
  requested_frame_count: 5,
  frame_count: 2,
  total_pending: 2,
  skipped_frames: 0,
  frames: [
    { frame: 'R02.jpg', pending: ['L1', 'L2'], skipped: false, reason: '' },
    { frame: 'R03.jpg', pending: [], skipped: false, reason: '' },
  ],
};

const CAPABILITY = {
  ok: true,
  tool_calling: true,
  vision: true,
  detected_color: 'red',
  message: 'ok',
};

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

describe('fetchTrackPreflight', () => {
  it('calls the track preflight endpoint with ordered query params', async () => {
    const fetchMock = vi.fn(async () => mockResponse(PREFLIGHT));
    vi.stubGlobal('fetch', fetchMock);

    const result = await fetchTrackPreflight({
      subject: '0001',
      series: '高剂量X线',
      frame: 'R01.jpg',
      frame_count: 5,
    });

    expect(result).toEqual(PREFLIGHT);
    expect(fetchMock).toHaveBeenCalledTimes(1);
    expect(fetchMock).toHaveBeenCalledWith(
      '/api/agent/track_preflight?subject=0001&series=%E9%AB%98%E5%89%82%E9%87%8FX%E7%BA%BF&frame=R01.jpg&frame_count=5',
      undefined,
    );
  });

  it('omits frame_count when not provided', async () => {
    const fetchMock = vi.fn(async () => mockResponse(PREFLIGHT));
    vi.stubGlobal('fetch', fetchMock);

    await fetchTrackPreflight({
      subject: '0001',
      series: '高剂量X线',
      frame: 'R01.jpg',
    });

    expect(fetchMock).toHaveBeenCalledWith(
      '/api/agent/track_preflight?subject=0001&series=%E9%AB%98%E5%89%82%E9%87%8FX%E7%BA%BF&frame=R01.jpg',
      undefined,
    );
  });
});

describe('testAgentCapabilities', () => {
  it('POSTs JSON overrides to the capabilities endpoint', async () => {
    const overrides = {
      base_url: 'http://127.0.0.1:9999/v1',
      model: 'vision-model',
      api_key: 'test-secret',
    };
    const fetchMock = vi.fn(async () => mockResponse(CAPABILITY));
    vi.stubGlobal('fetch', fetchMock);

    const result = await testAgentCapabilities(overrides);

    expect(result).toEqual(CAPABILITY);
    expect(fetchMock).toHaveBeenCalledTimes(1);
    expect(fetchMock).toHaveBeenCalledWith('/api/agent/test_capabilities', {
      method: 'POST',
      headers: { 'Content-Type': 'application/json' },
      body: JSON.stringify(overrides),
    });
  });
});
