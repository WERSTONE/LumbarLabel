import { act } from 'react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { initializeApiConfig } from '../api/client';
import { useWorkflowActions } from '../hooks/appState/useWorkflowActions';
import type { ContextResponse } from '../api/types';
import { flush, render } from './test_utils';

vi.mock('@tauri-apps/api/core', () => ({ invoke: vi.fn() }));

function mockResponse(body: unknown, status = 200) {
  return {
    ok: status >= 200 && status < 300,
    status,
    statusText: status >= 400 ? 'Error' : 'OK',
    text: async () => JSON.stringify(body),
  } as unknown as Response;
}

const context: ContextResponse = {
  subject: '0001',
  series: 'high',
  frame: 'f1.jpg',
  frame_index: 0,
  frame_count: 2,
  templates: {},
  repeat_ids: ['R1'],
  frame_detail: { width: 100, height: 100, vertebrae: {}, missing: {} },
} as ContextResponse;

function makeHarness() {
  const busyRef = { current: null as string | null };
  const activeRepeatRef = { current: null as string | null };
  const repeatIdsRef = { current: ['R1'] };
  const showToast = vi.fn();
  const setRepeatState = vi.fn((next: string | null) => {
    activeRepeatRef.current = next;
  });
  const setRepeatIdsBoth = vi.fn((ids: string[]) => {
    repeatIdsRef.current = ids;
  });
  const core = {
    candidateRef: { current: null },
    templateDraftRef: { current: null },
    busyRef,
    subjectRef: { current: '0001' },
    seriesRef: { current: 'high' },
    frameRef: { current: 'f1.jpg' },
    framesRef: { current: [] },
    contextRef: { current: context },
    selectedRef: { current: null },
    activeRepeatRef,
    repeatIdsRef,
    branchesRef: { current: [] },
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
    applyHistory: vi.fn(),
    applyBranches: vi.fn(),
    setRepeatState,
    setRepeatIdsBoth,
    setActiveVertebra: vi.fn(),
    setSelection: vi.fn(),
  };
  const nav = {
    loadContextFor: vi.fn(async () => context),
    openSeriesFrame: vi.fn(async () => context),
    refreshFrameListOnly: vi.fn(async () => []),
    refreshHistory: vi.fn(async () => undefined),
  };
  return { core, nav, showToast, activeRepeatRef, repeatIdsRef, setRepeatState, setRepeatIdsBoth };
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

describe('blind repeat enter/switch rollback', () => {
  it('does not commit repeat state when starting/creating a repeat fails', async () => {
    const { core, nav, setRepeatState, setRepeatIdsBoth, activeRepeatRef } = makeHarness();
    nav.loadContextFor.mockResolvedValueOnce(null as never);
    let actions!: ReturnType<typeof useWorkflowActions>;
    function Harness() {
      actions = useWorkflowActions(core as never, nav as never);
      return null;
    }
    const { unmount } = render(<Harness />);

    let result: string | null = null;
    await act(async () => {
      result = await actions.startRepeat('R2');
    });
    expect(result).toContain('进入盲标失败');
    expect(setRepeatState).not.toHaveBeenCalled();
    expect(setRepeatIdsBoth).not.toHaveBeenCalled();
    expect(activeRepeatRef.current).toBeNull();

    await act(async () => {
      result = await actions.startRepeat('bad id');
    });
    expect(result).toContain('盲标编号');
    expect(nav.loadContextFor).toHaveBeenCalledTimes(1);

    await act(async () => {
      result = await actions.startRepeat('R2');
    });
    expect(result).toBeNull();
    expect(setRepeatState).toHaveBeenCalledWith('R2');
    expect(nav.refreshFrameListOnly).toHaveBeenCalledWith('0001', 'high', 'R2');
    unmount();
  });

  it('keeps the previous repeat active when switching repeats fails', async () => {
    const { core, nav, activeRepeatRef, showToast } = makeHarness();
    activeRepeatRef.current = 'R1';
    nav.loadContextFor.mockResolvedValueOnce(null as never);
    let actions!: ReturnType<typeof useWorkflowActions>;
    function Harness() {
      actions = useWorkflowActions(core as never, nav as never);
      return null;
    }
    const { unmount } = render(<Harness />);
    act(() => {
      actions.selectRepeat(null);
    });
    await flush();
    expect(activeRepeatRef.current).toBe('R1');
    expect(showToast).toHaveBeenCalledWith(expect.stringContaining('已保留原状态'), 'error');
    unmount();
  });

  it('removes a missing/empty repeat from the list when delete reports 404', async () => {
    const { core, nav, repeatIdsRef, setRepeatIdsBoth, showToast } = makeHarness();
    vi.stubGlobal(
      'fetch',
      vi.fn(async () => mockResponse({ error: 'repeat not found' }, 404)),
    );
    let actions!: ReturnType<typeof useWorkflowActions>;
    function Harness() {
      actions = useWorkflowActions(core as never, nav as never);
      return null;
    }
    const { unmount } = render(<Harness />);
    let result: string | null = null;
    await act(async () => {
      result = await actions.deleteRepeat('R1');
    });
    expect(result).toBeNull();
    expect(setRepeatIdsBoth).toHaveBeenCalledWith([]);
    expect(repeatIdsRef.current).toEqual([]);
    expect(showToast).toHaveBeenCalledWith(expect.stringContaining('不存在'), 'info');
    unmount();
  });
});

describe('blind QC/export scope', () => {
  it('passes repeat and series to QC and preserves repeat when jumping to a QC issue', async () => {
    const { core, nav } = makeHarness();
    core.activeRepeatRef.current = 'R2';
    const fetchMock = vi.fn(async (_url: string) => mockResponse({ subject: '0001', count: 0, issues: [] }));
    vi.stubGlobal('fetch', fetchMock);
    let actions!: ReturnType<typeof useWorkflowActions>;
    function Harness() {
      actions = useWorkflowActions(core as never, nav as never);
      return null;
    }
    const { unmount } = render(<Harness />);
    await act(async () => {
      await actions.runQc({ series: 'high' });
    });
    const qcUrl = fetchMock.mock.calls[0][0] as string;
    expect(qcUrl).toContain('subject=0001');
    expect(qcUrl).toContain('series=high');
    expect(qcUrl).toContain('repeat=R2');

    await act(async () => {
      await actions.jumpToQcIssue({
        series: 'low',
        frame: 'f2.jpg',
        vertebra: 'L4',
        kind: 'angle_jump',
        value: 1,
        reference: '',
        message: '',
      });
    });
    expect(nav.openSeriesFrame).toHaveBeenCalledWith('low', 'f2.jpg', 'R2');
    unmount();
  });

  it('blocks export while a blind repeat is active', async () => {
    const { core, showToast } = makeHarness();
    core.activeRepeatRef.current = 'R1';
    const fetchMock = vi.fn();
    vi.stubGlobal('fetch', fetchMock);
    let actions!: ReturnType<typeof useWorkflowActions>;
    function Harness() {
      actions = useWorkflowActions(core as never, {} as never);
      return null;
    }
    const { unmount } = render(<Harness />);
    let result: string | null = null;
    await act(async () => {
      result = await actions.exportData('all', false);
    });
    expect(result).toContain('盲标模式下不可导出主标注');
    expect(showToast).toHaveBeenCalledWith(expect.stringContaining('盲标模式下不可导出'), 'info');
    expect(fetchMock).not.toHaveBeenCalled();
    unmount();
  });
});
