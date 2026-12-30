import { act } from 'react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { initializeApiConfig } from '../api/client';
import type { ExportSummary } from '../api/types';
import { ConfirmDialog } from '../components/ConfirmDialog';
import { ExportDialog } from '../components/ExportDialog';
import { Modal } from '../components/Modal';
import { ShortcutsDialog } from '../components/ShortcutsDialog';
import { Toast } from '../components/Toast';
import { click, findButton, flush, pressKey, render } from './test_utils';

vi.mock('@tauri-apps/api/core', () => ({ invoke: vi.fn() }));

function mockResponse(body: unknown) {
  return {
    ok: true,
    status: 200,
    statusText: 'OK',
    text: async () => JSON.stringify(body),
  } as unknown as Response;
}

const summary: ExportSummary = {
  subject: '0001',
  frames: {
    total: 2,
    confirmed: 1,
    partial: 0,
    draft: 0,
    none: 1,
    with_drafts: 0,
    with_ai_drafts: 0,
  },
  measurements: { total: 7, confirmed: 7, draft: 0, ai_drafts: 0 },
  missing: { total: 0, confirmed: 0, draft: 0, ai_drafts: 0 },
  drafts_total: 0,
  ai_drafts_total: 0,
};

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

describe('Shared dialog and feedback primitives', () => {
  it('ConfirmDialog keeps alertdialog semantics, initial focus on cancel and Escape dismissal', async () => {
    const onCancel = vi.fn();
    const onConfirm = vi.fn();
    const { unmount } = render(
      <ConfirmDialog
        title="覆盖记录？"
        message="覆盖后不可恢复。"
        confirmLabel="覆盖"
        danger
        onCancel={onCancel}
        onConfirm={onConfirm}
      />,
    );
    await flush(2);
    await act(async () => {
      await new Promise<void>((resolve) => {
        window.requestAnimationFrame(() => resolve());
      });
    });
    const panel = document.querySelector<HTMLElement>('.modal-panel');
    expect(panel?.getAttribute('role')).toBe('alertdialog');
    expect(panel?.getAttribute('aria-modal')).toBe('true');
    expect(panel?.querySelector('.modal-title')?.textContent).toBe('覆盖记录？');
    expect(document.activeElement?.textContent?.trim()).toBe('取消');

    const confirm = findButton('覆盖');
    expect(confirm?.className).toContain('btn-destructive');
    click(confirm);
    expect(onConfirm).toHaveBeenCalledTimes(1);

    pressKey('Escape');
    expect(onCancel).toHaveBeenCalledTimes(1);
    unmount();
  });

  it('Modal renders a scrollable body with wrapped title and disabled close guard', () => {
    const onClose = vi.fn();
    const { unmount } = render(
      <Modal title="很长的标题用于验证换行" onClose={onClose} closeDisabled>
        <div>内容</div>
      </Modal>,
    );
    expect(document.querySelector('.modal-body')).not.toBeNull();
    expect(document.querySelector('.modal-header .modal-title')).not.toBeNull();
    const close = document.querySelector<HTMLButtonElement>('button[aria-label="关闭"]');
    expect(close?.disabled).toBe(true);
    click(close);
    pressKey('Escape');
    expect(onClose).not.toHaveBeenCalled();
    unmount();
  });

  it('Toast keeps status/alert roles and dismisses through its close button', () => {
    const onDismiss = vi.fn();
    const { unmount } = render(
      <Toast toast={{ id: 7, message: '已导出', tone: 'info' }} onDismiss={onDismiss} />,
    );
    const toast = document.querySelector<HTMLElement>('.toast');
    expect(toast?.getAttribute('role')).toBe('status');
    expect(toast?.getAttribute('aria-live')).toBe('polite');
    click(document.querySelector<HTMLButtonElement>('button[aria-label="关闭提示"]'));
    expect(onDismiss).toHaveBeenCalledWith(7);
    unmount();

    const error = render(
      <Toast toast={{ id: 8, message: '保存失败', tone: 'error' }} onDismiss={vi.fn()} />,
    );
    expect(document.querySelector('.toast')?.getAttribute('role')).toBe('alert');
    error.unmount();
  });

  it('ShortcutsDialog groups shortcuts into labelled sections and closes on Escape', () => {
    const onClose = vi.fn();
    const { unmount } = render(<ShortcutsDialog onClose={onClose} />);
    const groups = document.querySelectorAll('.shortcut-group');
    expect(groups.length).toBeGreaterThanOrEqual(4);
    const headings = Array.from(groups).map(
      (group) => group.querySelector('.shortcut-group-title')?.textContent ?? '',
    );
    expect(headings).toContain('导航与视图');
    expect(headings).toContain('标注管理');
    for (const group of Array.from(groups)) {
      expect(group.querySelectorAll('.shortcut-row kbd').length).toBeGreaterThan(0);
    }
    pressKey('Escape');
    expect(onClose).toHaveBeenCalledTimes(1);
    unmount();
  });
});

describe('Export dialog compact option details', () => {
  it('exposes one-line descriptions with full detail in title and preserves QC scope semantics', async () => {
    vi.stubGlobal(
      'fetch',
      vi.fn(async (input: RequestInfo | URL) => {
        const url = new URL(typeof input === 'string' ? input : input.toString(), 'http://localhost');
        if (url.pathname === '/api/series') return mockResponse({ subject: '0001', series: [] });
        if (url.pathname === '/api/export/history') return mockResponse({ entries: [] });
        return mockResponse({});
      }),
    );
    const { unmount } = render(
      <ExportDialog
        subject="0001"
        onClose={() => undefined}
        onExport={vi.fn(async () => null)}
        onLoadSummary={vi.fn(async () => summary)}
      />,
    );
    await flush(3);
    const options = Array.from(document.querySelectorAll<HTMLButtonElement>('.export-option'));
    expect(options).toHaveLength(5);
    for (const option of options) {
      const description = option.querySelector<HTMLElement>('.export-option-text span');
      expect(description?.getAttribute('title')).toBeTruthy();
      expect((description?.textContent ?? '').length).toBeLessThan(60);
    }
    expect(options[4].textContent).toContain('不应用“仅导出已确认记录”过滤');
    expect(options[4].textContent).toContain('不受导出范围影响');
    unmount();
  });
});
