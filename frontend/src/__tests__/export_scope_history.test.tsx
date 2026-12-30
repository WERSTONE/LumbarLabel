import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { initializeApiConfig } from '../api/client';
import type {
  ExportHistoryEntry,
  ExportScope,
  ExportSummary,
  FramesResponse,
  SeriesResponse,
} from '../api/types';
import { ExportDialog } from '../components/ExportDialog';
import { click, findButton, flush, render } from './test_utils';

vi.mock('@tauri-apps/api/core', () => ({ invoke: vi.fn() }));

function mockResponse(body: unknown, status = 200) {
  return {
    ok: status >= 200 && status < 300,
    status,
    statusText: status >= 400 ? 'Error' : 'OK',
    text: async () => JSON.stringify(body),
  } as unknown as Response;
}

function requestUrl(input: RequestInfo | URL): string {
  return typeof input === 'string' ? input : input instanceof URL ? input.href : input.url;
}

const summary: ExportSummary = {
  subject: '0001',
  frames: {
    total: 6,
    confirmed: 2,
    partial: 1,
    draft: 1,
    none: 2,
    with_drafts: 1,
    with_ai_drafts: 1,
  },
  measurements: { total: 10, confirmed: 8, draft: 2, ai_drafts: 1 },
  missing: { total: 1, confirmed: 1, draft: 0, ai_drafts: 0 },
  drafts_total: 2,
  ai_drafts_total: 1,
};

function framesFor(subject: string, series: string, stems: string[]): FramesResponse {
  return {
    subject,
    series,
    count: stems.length,
    offset: 0,
    frames: stems.map((stem) => ({
      name: `${stem}.jpg`,
      stem,
      status: 'none',
    })),
  };
}

function seriesResponse(names: string[]): SeriesResponse {
  return {
    subject: '0001',
    series: names.map((name) => ({ name, count: 3 })),
  };
}

function selectDropdownOption(ariaLabel: string, optionText: string) {
  click(document.querySelector<HTMLButtonElement>(`button[aria-label="${ariaLabel}"]`));
  const option = Array.from(
    document.querySelectorAll<HTMLElement>('[role="option"]'),
  ).find((element) => element.textContent?.trim() === optionText);
  click(option ?? null);
}

beforeEach(async () => {
  window.localStorage.clear();
  delete (window as unknown as Record<string, unknown>).__TAURI_INTERNALS__;
  delete (window as unknown as Record<string, unknown>).__TAURI__;
  await initializeApiConfig();
});

afterEach(() => {
  vi.unstubAllGlobals();
  window.localStorage.clear();
  document.body.innerHTML = '';
});

describe('ExportDialog range presets and history', () => {
  it('queries scoped summary/export and ignores scope for qc_report', async () => {
    vi.stubGlobal(
      'fetch',
      vi.fn(async (input: RequestInfo | URL) => {
        const url = new URL(requestUrl(input), 'http://localhost');
        if (url.pathname === '/api/series') {
          return mockResponse(seriesResponse(['high', 'low']));
        }
        if (url.pathname === '/api/frames') {
          return mockResponse(framesFor('0001', url.searchParams.get('series') ?? '', ['f1', 'f2', 'f3']));
        }
        if (url.pathname === '/api/export/history') {
          return mockResponse({ entries: [] });
        }
        return mockResponse({});
      }),
    );
    const onExport = vi.fn(async () => null);
    const onLoadSummary = vi.fn(async (_scope?: ExportScope) => summary);
    const onClose = vi.fn();
    const { unmount } = render(
      <ExportDialog
        subject="0001"
        onClose={onClose}
        onExport={onExport}
        onLoadSummary={onLoadSummary}
      />,
    );
    await flush(3);
    expect(onLoadSummary).toHaveBeenLastCalledWith(undefined);

    click(findButton('指定序列'));
    await flush(3);
    expect(onLoadSummary).toHaveBeenLastCalledWith({ series: 'high' });
    expect(document.body.textContent).toContain('当前统计范围：序列 high');

    selectDropdownOption('选择导出序列', 'low');
    await flush(3);
    expect(onLoadSummary).toHaveBeenLastCalledWith({ series: 'low' });

    click(document.querySelector('button[aria-label="仅导出已确认记录"]'));
    const options = Array.from(document.querySelectorAll<HTMLButtonElement>('.export-option'));
    click(options[0]);
    await flush(3);
    expect(onExport).toHaveBeenLastCalledWith('csv', true, { series: 'low' });
    expect(onClose).toHaveBeenCalled();

    click(options[4]);
    await flush(3);
    const qcCall = onExport.mock.calls.at(-1) as unknown[] | undefined;
    expect(qcCall?.[0]).toBe('qc_report');
    expect(qcCall?.[1]).toBe(true);
    expect(qcCall?.[2]).toBeUndefined();
    expect(options[4].textContent).toContain('不受导出范围影响');
    const saved = JSON.parse(
      window.localStorage.getItem('lumbarlabel.exportPreset:0001') ?? '{}',
    ) as Record<string, unknown>;
    expect(saved).toMatchObject({
      confirmedOnly: true,
      scopeMode: 'series',
      series: 'low',
    });
    unmount();
  });

  it('loads range frames, blocks invalid start/end order and passes frame scope', async () => {
    const framesCalls: string[] = [];
    vi.stubGlobal(
      'fetch',
      vi.fn(async (input: RequestInfo | URL) => {
        const url = new URL(requestUrl(input), 'http://localhost');
        if (url.pathname === '/api/series') {
          return mockResponse(seriesResponse(['high']));
        }
        if (url.pathname === '/api/frames') {
          framesCalls.push(url.search);
          return mockResponse(framesFor('0001', 'high', ['f1', 'f2', 'f3']));
        }
        if (url.pathname === '/api/export/history') {
          return mockResponse({ entries: [] });
        }
        return mockResponse({});
      }),
    );
    const onExport = vi.fn(async () => null);
    const onLoadSummary = vi.fn(async (_scope?: ExportScope) => summary);
    const { unmount } = render(
      <ExportDialog
        subject="0001"
        onClose={() => undefined}
        onExport={onExport}
        onLoadSummary={onLoadSummary}
      />,
    );
    await flush(3);

    click(findButton('指定序列帧区间'));
    await flush(4);
    expect(framesCalls.some((search) => search.includes('series=high') && search.includes('limit=5000'))).toBe(true);
    expect(onLoadSummary).toHaveBeenLastCalledWith({
      series: 'high',
      frame_start: 'f1',
      frame_end: 'f3',
    });
    expect(document.body.textContent).toContain('当前统计范围：序列 high · 帧 f1–f3');

    selectDropdownOption('选择结束帧', 'f2');
    await flush(3);
    expect(onLoadSummary).toHaveBeenLastCalledWith({
      series: 'high',
      frame_start: 'f1',
      frame_end: 'f2',
    });

    const summaryCallsBeforeInvalid = onLoadSummary.mock.calls.length;
    selectDropdownOption('选择起始帧', 'f3');
    await flush(2);
    expect(document.body.textContent).toContain('起始帧不能晚于结束帧');
    expect(onLoadSummary.mock.calls.length).toBe(summaryCallsBeforeInvalid);
    const options = Array.from(document.querySelectorAll<HTMLButtonElement>('.export-option'));
    expect(options.slice(0, 4).every((option) => option.disabled)).toBe(true);
    expect(options[4].disabled).toBe(false);
    click(options[4]);
    await flush(3);
    expect(onExport).toHaveBeenCalledTimes(1);
    expect(onExport.mock.calls[0]).toEqual(['qc_report', false]);
    unmount();
  });

  it('keeps the QC report available when summary loading/error blocks normal exports', async () => {
    vi.stubGlobal(
      'fetch',
      vi.fn(async (input: RequestInfo | URL) => {
        const url = new URL(requestUrl(input), 'http://localhost');
        if (url.pathname === '/api/series') {
          return mockResponse(seriesResponse(['high']));
        }
        if (url.pathname === '/api/export/history') {
          return mockResponse({ entries: [] });
        }
        return mockResponse({});
      }),
    );
    const onExport = vi.fn(async () => null);
    const onLoadSummary = vi.fn(async () => {
      throw new Error('统计失败');
    });
    const { unmount } = render(
      <ExportDialog
        subject="0001"
        onClose={() => undefined}
        onExport={onExport}
        onLoadSummary={onLoadSummary}
      />,
    );
    await flush(4);
    expect(document.body.textContent).toContain('统计失败');
    expect(document.body.textContent).toContain(
      '当前范围预检（质控报告不受范围影响，始终导出全对象全部帧）',
    );
    const options = Array.from(document.querySelectorAll<HTMLButtonElement>('.export-option'));
    expect(options.slice(0, 4).every((option) => option.disabled)).toBe(true);
    expect(options[4].disabled).toBe(false);
    click(options[4]);
    await flush(2);
    expect(onExport).toHaveBeenCalledTimes(1);
    expect(onExport.mock.calls[0]).toEqual(['qc_report', false]);
    unmount();
  });

  it('restores saved scope preset from localStorage and ignores removed series', async () => {
    window.localStorage.setItem(
      'lumbarlabel.exportPreset:0001',
      JSON.stringify({
        confirmedOnly: true,
        scopeMode: 'range',
        series: 'low',
        frameStart: 'f2',
        frameEnd: 'f3',
      }),
    );
    vi.stubGlobal(
      'fetch',
      vi.fn(async (input: RequestInfo | URL) => {
        const url = new URL(requestUrl(input), 'http://localhost');
        if (url.pathname === '/api/series') {
          return mockResponse(seriesResponse(['high', 'low']));
        }
        if (url.pathname === '/api/frames') {
          return mockResponse(framesFor('0001', url.searchParams.get('series') ?? '', ['f1', 'f2', 'f3']));
        }
        if (url.pathname === '/api/export/history') {
          return mockResponse({ entries: [] });
        }
        return mockResponse({});
      }),
    );
    const onLoadSummary = vi.fn(async (_scope?: ExportScope) => summary);
    const first = render(
      <ExportDialog
        subject="0001"
        onClose={() => undefined}
        onExport={vi.fn(async () => null)}
        onLoadSummary={onLoadSummary}
      />,
    );
    await flush(4);
    expect(onLoadSummary).toHaveBeenLastCalledWith({
      series: 'low',
      frame_start: 'f2',
      frame_end: 'f3',
    });
    expect(document.body.textContent).toContain('当前统计范围：序列 low · 帧 f2–f3');
    expect(
      document
        .querySelector<HTMLButtonElement>('button[aria-label="仅导出已确认记录"]')
        ?.getAttribute('aria-checked'),
    ).toBe('true');
    first.unmount();

    window.localStorage.setItem(
      'lumbarlabel.exportPreset:0001',
      JSON.stringify({
        confirmedOnly: false,
        scopeMode: 'series',
        series: 'missing-series',
        frameStart: '',
        frameEnd: '',
      }),
    );
    const secondSummary = vi.fn(async (_scope?: ExportScope) => summary);
    const second = render(
      <ExportDialog
        subject="0001"
        onClose={() => undefined}
        onExport={vi.fn(async () => null)}
        onLoadSummary={secondSummary}
      />,
    );
    await flush(4);
    expect(secondSummary).toHaveBeenLastCalledWith(undefined);
    const allButton = findButton('全部序列');
    expect(allButton?.getAttribute('aria-pressed')).toBe('true');
    second.unmount();
  });

  it('renders export history entries with empty, error and retry states', async () => {
    const entries: ExportHistoryEntry[] = [
      {
        id: 'h1',
        subject: '0001',
        format: 'csv',
        series: 'high',
        frame_start: null,
        frame_end: null,
        confirmed_only: true,
        filename: '0001_high_measurements.csv.zip',
        created_at: '2025-01-02T03:04:05Z',
      },
      {
        id: 'h2',
        subject: '0001',
        format: 'branches',
        series: null,
        frame_start: null,
        frame_end: null,
        confirmed_only: false,
        filename: '0001_branches.csv.zip',
        created_at: 'not-a-date',
      },
    ];
    let historyCalls = 0;
    vi.stubGlobal(
      'fetch',
      vi.fn(async (input: RequestInfo | URL) => {
        const url = new URL(requestUrl(input), 'http://localhost');
        if (url.pathname === '/api/series') {
          return mockResponse(seriesResponse(['high']));
        }
        if (url.pathname === '/api/export/history') {
          historyCalls += 1;
          if (historyCalls === 1) return mockResponse({ error: '历史不可用' }, 500);
          if (historyCalls === 2) return mockResponse({ entries });
          return mockResponse({ entries: [] });
        }
        return mockResponse({});
      }),
    );
    const first = render(
      <ExportDialog
        subject="0001"
        onClose={() => undefined}
        onExport={vi.fn(async () => null)}
        onLoadSummary={vi.fn(async () => summary)}
      />,
    );
    await flush(3);
    expect(document.body.textContent).toContain('导出历史加载失败');
    const historyRoot = document.querySelector<HTMLElement>('.export-history');
    click(findButton('重试', historyRoot ?? document));
    await flush(3);
    expect(document.body.textContent).toContain('测量表');
    expect(document.body.textContent).toContain('0001_high_measurements.csv.zip');
    expect(document.body.textContent).toContain('序列 high');
    expect(document.body.textContent).toContain('仅已确认');
    expect(document.body.textContent).toContain('分支');
    expect(document.body.textContent).toContain('全部');
    const fileNode = document.querySelector<HTMLElement>('.export-history-file');
    expect(fileNode?.getAttribute('title')).toBe('0001_high_measurements.csv.zip');
    first.unmount();

    const second = render(
      <ExportDialog
        subject="0001"
        onClose={() => undefined}
        onExport={vi.fn(async () => null)}
        onLoadSummary={vi.fn(async () => summary)}
      />,
    );
    await flush(3);
    expect(document.body.textContent).toContain('暂无导出记录');
    second.unmount();
  });
});
