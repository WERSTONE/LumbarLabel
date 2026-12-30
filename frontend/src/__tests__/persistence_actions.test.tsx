import { act } from 'react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { initializeApiConfig } from '../api/client';
import { usePersistenceActions } from '../hooks/appState/usePersistenceActions';
import { useTemplateActions } from '../hooks/appState/useTemplateActions';
import type { ContextResponse, Transform } from '../api/types';
import { render } from './test_utils';

vi.mock('@tauri-apps/api/core', () => ({ invoke: vi.fn() }));

function mockResponse(body: unknown, status = 200) {
  return {
    ok: status >= 200 && status < 300,
    status,
    statusText: status === 409 ? 'Conflict' : 'OK',
    text: async () => JSON.stringify(body),
  } as unknown as Response;
}

const transform: Transform = { cx: 10, cy: 20, lam: 1, phi_deg: 0 };

function makeContext(reviewState: 'confirmed' | 'draft', kind: 'measurement' | 'missing' = 'measurement'): ContextResponse {
  return {
    subject: '0001',
    series: 'high',
    frame: 'f1.jpg',
    frame_index: 0,
    frame_count: 1,
    templates: {},
    frame_detail: {
      width: 100,
      height: 100,
      vertebrae:
        kind === 'measurement'
          ? {
              L3: {
                contour: [],
                centroid: [10, 20],
                angle_deg: 0,
                sign: 1,
                area_px2: 1,
                review_state: reviewState,
                source: 'web',
                transform,
                template_version: 1,
                template_source: 'high/f1.jpg',
              },
            }
          : {},
      missing:
        kind === 'missing'
          ? { L3: { reason: 'occluded', position: 'missing', direction: 'missing', review_state: reviewState, source: 'human' } }
          : {},
    },
  } as ContextResponse;
}

function baseCore(context: ContextResponse, options: { candidate?: boolean } = {}) {
  const busyRef = { current: null as string | null };
  const showToast = vi.fn();
  const core = {
    candidateRef: {
      current: options.candidate
        ? {
            vertebra: 'L3',
            template: { version: 1, source_image: 'high/f1.jpg', sign: 1 },
            transform,
            sign: 1,
            stage: 'transform',
            editing: true,
          }
        : null,
    },
    templateDraftRef: { current: null },
    busyRef,
    subjectRef: { current: '0001' },
    seriesRef: { current: 'high' },
    frameRef: { current: 'f1.jpg' },
    selectedRef: { current: 'L3' },
    contextRef: { current: context },
    vertebraRef: { current: 'L3' },
    activeRepeatRef: { current: null as string | null },
    showToast,
    beginBusy: vi.fn((label: string) => {
      if (busyRef.current) return false;
      busyRef.current = label;
      return true;
    }),
    endBusy: vi.fn(() => {
      busyRef.current = null;
    }),
    rememberTransform: vi.fn(),
    applyCandidate: vi.fn(),
    setActiveVertebra: vi.fn(),
    setSelection: vi.fn(),
  };
  const nav = {
    loadContextFor: vi.fn(async () => context),
    stepFrameInternal: vi.fn(async () => true),
  };
  return { core, nav, showToast };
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

describe('confirmed protection in persistence actions', () => {
  it('requires overwrite flag before confirmCurrent rewrites an existing confirmed measurement', async () => {
    const fetchMock = vi.fn(async () => mockResponse({ ok: true }));
    vi.stubGlobal('fetch', fetchMock);
    const context = makeContext('confirmed');
    const { core, nav, showToast } = baseCore(context, { candidate: true });
    let actions!: ReturnType<typeof usePersistenceActions>;
    function Harness() {
      actions = usePersistenceActions(core as never, nav as never);
      return null;
    }
    const { unmount } = render(<Harness />);

    await act(async () => {
      await actions.confirmCurrent(false);
    });
    expect(fetchMock).not.toHaveBeenCalled();
    expect(showToast).toHaveBeenCalledWith(expect.stringContaining('再次确认'), 'info');

    await act(async () => {
      await actions.confirmCurrent(false, { overwriteConfirmed: true });
    });
    expect(fetchMock).toHaveBeenCalledTimes(1);
    const [url, init] = fetchMock.mock.calls[0] as unknown as [string, RequestInit];
    expect(url).toBe('/api/measurements/save');
    expect(JSON.parse(String(init.body))).toMatchObject({
      review_state: 'confirmed',
      overwrite_confirmed: true,
    });
    unmount();
  });

  it('sends overwrite_confirmed on missing submit/clear only with explicit confirmation', async () => {
    const fetchMock = vi.fn(async () => mockResponse({ ok: true }));
    vi.stubGlobal('fetch', fetchMock);
    const context = makeContext('confirmed', 'missing');
    const { core, nav } = baseCore(context);
    let actions!: ReturnType<typeof usePersistenceActions>;
    function Harness() {
      actions = usePersistenceActions(core as never, nav as never);
      return null;
    }
    const { unmount } = render(<Harness />);
    const payload = { reason: 'occluded', note: '', position: 'missing', direction: 'missing' };

    let result: string | null = null;
    await act(async () => {
      result = await actions.submitMissing(payload, { reviewState: 'draft' });
    });
    expect(result).toContain('再次确认');
    expect(fetchMock).not.toHaveBeenCalled();

    await act(async () => {
      result = await actions.submitMissing(payload, {
        reviewState: 'draft',
        overwriteConfirmed: true,
      });
    });
    expect(result).toBeNull();
    expect(fetchMock).toHaveBeenCalledTimes(1);
    const [missingUrl, missingInit] = fetchMock.mock.calls[0] as unknown as [string, RequestInit];
    expect(missingUrl).toBe('/api/missing');
    expect(JSON.parse(String(missingInit.body))).toMatchObject({
      review_state: 'draft',
      overwrite_confirmed: true,
    });

    await act(async () => {
      result = await actions.clearMissing('L3');
    });
    expect(result).toContain('再次确认');
    expect(fetchMock).toHaveBeenCalledTimes(1);

    await act(async () => {
      result = await actions.clearMissing('L3', { overwriteConfirmed: true });
    });
    expect(result).toBeNull();
    expect(fetchMock).toHaveBeenCalledTimes(2);
    const [clearUrl, clearInit] = fetchMock.mock.calls[1] as unknown as [string, RequestInit];
    expect(clearUrl).toBe('/api/missing/clear');
    expect(JSON.parse(String(clearInit.body))).toMatchObject({ overwrite_confirmed: true });
    unmount();
  });
});

describe('flipAction confirmed protection and blind template lock', () => {
  function makeTemplateCore(activeRepeat: string | null = null) {
    const context = makeContext('confirmed');
    const busyRef = { current: null as string | null };
    const showToast = vi.fn();
    const core = {
      candidateRef: { current: null },
      templateDraftRef: { current: null },
      templateChoicesRef: { current: {} },
      lastTransformsRef: { current: new Map() },
      subjectRef: { current: '0001' },
      seriesRef: { current: 'high' },
      frameRef: { current: 'f1.jpg' },
      vertebraRef: { current: 'L3' },
      selectedRef: { current: 'L3' },
      contextRef: { current: context },
      busyRef,
      guidanceRef: { current: null },
      activeRepeatRef: { current: activeRepeat },
      candidate: null,
      templateDraft: null,
      busy: null,
      subject: '0001',
      series: 'high',
      frame: 'f1.jpg',
      setCandidate: vi.fn(),
      setTemplateDraft: vi.fn(),
      setGuidance: vi.fn(),
      setTemplateChoices: vi.fn(),
      showToast,
      beginBusy: vi.fn((label: string) => {
        if (busyRef.current) return false;
        busyRef.current = label;
        return true;
      }),
      endBusy: vi.fn(() => {
        busyRef.current = null;
      }),
      applyCandidate: vi.fn(),
      applyTemplateDraft: vi.fn(),
      setActiveVertebra: vi.fn(),
      setSelection: vi.fn(),
    };
    const nav = {
      loadContextFor: vi.fn(async () => context),
      openSeriesFrame: vi.fn(async () => context),
    };
    return { core, nav, showToast };
  }

  it('requires explicit overwrite and forwards the flag when flipping confirmed direction', async () => {
    const fetchMock = vi.fn(async () => mockResponse({ ok: true }));
    vi.stubGlobal('fetch', fetchMock);
    const { core, nav } = makeTemplateCore();
    let actions!: ReturnType<typeof useTemplateActions>;
    function Harness() {
      actions = useTemplateActions(core as never, nav as never);
      return null;
    }
    const { unmount } = render(<Harness />);

    let result: string | null = null;
    await act(async () => {
      result = await actions.flipAction();
    });
    expect(result).toContain('再次确认');
    expect(fetchMock).not.toHaveBeenCalled();

    await act(async () => {
      result = await actions.flipAction({ overwriteConfirmed: true });
    });
    expect(result).toBeNull();
    expect(fetchMock).toHaveBeenCalledTimes(1);
    const [url, init] = fetchMock.mock.calls[0] as unknown as [string, RequestInit];
    expect(url).toBe('/api/measurements/save');
    expect(JSON.parse(String(init.body))).toMatchObject({
      sign: -1,
      review_state: 'confirmed',
      overwrite_confirmed: true,
    });
    unmount();
  });

  it('blocks creating/template editing while a blind repeat is active', async () => {
    const fetchMock = vi.fn(async () => mockResponse({ ok: true }));
    vi.stubGlobal('fetch', fetchMock);
    const { core, nav, showToast } = makeTemplateCore('R1');
    let actions!: ReturnType<typeof useTemplateActions>;
    function Harness() {
      actions = useTemplateActions(core as never, nav as never);
      return null;
    }
    const { unmount } = render(<Harness />);
    act(() => {
      actions.startNewTemplate('L3');
    });
    expect(showToast).toHaveBeenCalledWith(expect.stringContaining('不可修改共享模板'), 'error');
    expect(core.applyTemplateDraft).not.toHaveBeenCalled();
    unmount();
  });
});
