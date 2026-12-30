import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { initializeApiConfig } from '../api/client';
import type {
  BackupCreateResponse,
  BackupRestoreResponse,
  BackupStatusResponse,
  ExportSummary,
} from '../api/types';
import { BackupDialog } from '../components/BackupDialog';
import { ExportDialog } from '../components/ExportDialog';
import { Titlebar } from '../components/Titlebar';
import {
  click,
  findButton,
  flush,
  render,
} from './test_utils';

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

const baseStatus: BackupStatusResponse = {
  subject: '0001',
  health: { ok: true, issue_count: 0, issues: [], truncated: false },
  backups: [],
  last_backup: null,
};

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

beforeEach(async () => {
  delete (window as unknown as Record<string, unknown>).__TAURI_INTERNALS__;
  delete (window as unknown as Record<string, unknown>).__TAURI__;
  await initializeApiConfig();
});

afterEach(() => {
  vi.unstubAllGlobals();
  document.body.innerHTML = '';
});

describe('BackupDialog health, backup and restore', () => {
  it('shows read-only health issues and backup metadata', async () => {
    vi.stubGlobal(
      'fetch',
      vi.fn(async (input: RequestInfo | URL) => {
        const url = new URL(requestUrl(input), 'http://localhost');
        if (url.pathname === '/api/backup') {
          return mockResponse({
            ...baseStatus,
            health: {
              ok: false,
              issue_count: 2,
              issues: [
                { kind: 'invalid_json', path: 'D:/data/0001/.anno/frames.json', detail: 'Unexpected token' },
                { kind: 'quarantined', path: 'D:/data/0001/.anno/frames.json.corrupt-1', detail: '已隔离' },
              ],
              truncated: false,
            },
            backups: [
              {
                name: 'backup-20250102.zip',
                created_at: '2025-01-02T03:04:05Z',
                size_bytes: 2048,
              },
            ],
            last_backup: '2025-01-02T03:04:05Z',
          });
        }
        return mockResponse({});
      }),
    );
    const { unmount } = render(
      <BackupDialog subject="0001" onClose={vi.fn()} onRestored={vi.fn()} />,
    );
    await flush();
    expect(document.body.textContent).toContain('发现 2 条提示');
    expect(document.body.textContent).toContain('JSON 损坏/无法解析');
    expect(document.body.textContent).toContain('已隔离文件 .corrupt-*');
    expect(document.body.textContent).toContain('D:/data/0001/.anno/frames.json');
    expect(document.body.textContent).toContain('Unexpected token');
    expect(document.body.textContent).toContain('扫描为只读操作，不会自动改名或删除文件');
    expect(document.body.textContent).toContain('最近备份');
    expect(document.body.textContent).toContain('backup-20250102.zip');
    expect(document.body.textContent).toContain('2.0 KB');
    unmount();
  });

  it('reports backup status after initial and silent status loads, but not on errors', async () => {
    let statusCalls = 0;
    vi.stubGlobal(
      'fetch',
      vi.fn(async (input: RequestInfo | URL, init?: RequestInit) => {
        const url = new URL(requestUrl(input), 'http://localhost');
        if (url.pathname === '/api/backup' && (!init?.method || init.method === 'GET')) {
          statusCalls += 1;
          if (statusCalls === 1) return mockResponse({ error: '状态读取失败' }, 500);
          if (statusCalls === 2) return mockResponse(baseStatus);
          return mockResponse({
            ...baseStatus,
            last_backup: '2025-01-02T03:04:05Z',
            backups: [
              { name: 'manual-1.zip', created_at: '2025-01-02T03:04:05Z', size_bytes: 2048 },
            ],
          });
        }
        if (url.pathname === '/api/backup/create') {
          return mockResponse({
            ok: true,
            subject: '0001',
            backup: {
              name: 'manual-1.zip',
              created_at: '2025-01-02T03:04:05Z',
              size_bytes: 2048,
              files_count: 1,
            },
          });
        }
        return mockResponse({});
      }),
    );
    const onStatusChange = vi.fn();
    const { unmount } = render(
      <BackupDialog
        subject="0001"
        onClose={vi.fn()}
        onRestored={vi.fn()}
        onStatusChange={onStatusChange}
      />,
    );
    await flush();
    expect(onStatusChange).not.toHaveBeenCalled();
    click(findButton('重试'));
    await flush(3);
    expect(onStatusChange).toHaveBeenCalledTimes(1);
    expect(onStatusChange.mock.calls[0][0]).toMatchObject({
      subject: '0001',
      backups: [],
    });
    click(findButton('立即备份'));
    await flush(4);
    expect(onStatusChange).toHaveBeenCalledTimes(2);
    expect(onStatusChange.mock.calls[1][0]).toMatchObject({
      subject: '0001',
      last_backup: '2025-01-02T03:04:05Z',
    });
    unmount();
  });

  it('creates a backup and refreshes the list', async () => {
    let statusCalls = 0;
    vi.stubGlobal(
      'fetch',
      vi.fn(async (input: RequestInfo | URL, init?: RequestInit) => {
        const url = new URL(requestUrl(input), 'http://localhost');
        if (url.pathname === '/api/backup' && (!init?.method || init.method === 'GET')) {
          statusCalls += 1;
          if (statusCalls === 1) return mockResponse(baseStatus);
          return mockResponse({
            ...baseStatus,
            backups: [
              { name: 'manual-1.zip', created_at: '2025-01-02T03:04:05Z', size_bytes: 4096 },
            ],
            last_backup: '2025-01-02T03:04:05Z',
          });
        }
        if (url.pathname === '/api/backup/create') {
          expect(JSON.parse(String(init?.body))).toEqual({ subject: '0001' });
          const created: BackupCreateResponse = {
            ok: true,
            subject: '0001',
            backup: {
              name: 'manual-1.zip',
              created_at: '2025-01-02T03:04:05Z',
              size_bytes: 4096,
              files_count: 4,
            },
          };
          return mockResponse(created);
        }
        return mockResponse({});
      }),
    );
    const onNotify = vi.fn();
    const { unmount } = render(
      <BackupDialog
        subject="0001"
        onClose={vi.fn()}
        onRestored={vi.fn()}
        onNotify={onNotify}
      />,
    );
    await flush();
    expect(document.body.textContent).toContain('标注文件状态正常');
    expect(document.body.textContent).toContain('还没有备份');
    click(findButton('立即备份'));
    await flush(4);
    expect(statusCalls).toBe(2);
    expect(document.body.textContent).toContain('已创建备份 manual-1.zip');
    expect(document.body.textContent).toContain('manual-1.zip');
    expect(onNotify).toHaveBeenCalledWith(expect.stringContaining('manual-1.zip'), 'success');
    unmount();
  });

  it('requires explicit confirmation before restoring and reports restored files', async () => {
    let restoreBody: Record<string, unknown> | null = null;
    let statusCalls = 0;
    vi.stubGlobal(
      'fetch',
      vi.fn(async (input: RequestInfo | URL, init?: RequestInit) => {
        const url = new URL(requestUrl(input), 'http://localhost');
        if (url.pathname === '/api/backup' && (!init?.method || init.method === 'GET')) {
          statusCalls += 1;
          return mockResponse({
            ...baseStatus,
            backups: [
              { name: 'safety-0.zip', created_at: '2025-01-01T03:04:05Z', size_bytes: 1024 },
            ],
            last_backup: '2025-01-01T03:04:05Z',
          });
        }
        if (url.pathname === '/api/backup/restore') {
          restoreBody = JSON.parse(String(init?.body)) as Record<string, unknown>;
          const response: BackupRestoreResponse = {
            ok: true,
            subject: '0001',
            restored_from: 'safety-0.zip',
            restored_files: 3,
            safety_backup: 'safety-auto.zip',
          };
          return mockResponse(response);
        }
        return mockResponse({});
      }),
    );
    const onRestored = vi.fn();
    const onNotify = vi.fn();
    const { unmount } = render(
      <BackupDialog
        subject="0001"
        onClose={vi.fn()}
        onRestored={onRestored}
        onNotify={onNotify}
      />,
    );
    await flush();
    click(findButton('恢复'));
    expect(restoreBody).toBeNull();
    expect(document.body.textContent).toContain(
      '将用备份 safety-0.zip 替换当前对象标注（templates/series/frames/repeats）',
    );
    expect(document.body.textContent).toContain('会覆盖包括已确认记录在内的当前标注');
    click(findButton('恢复并覆盖'));
    await flush(4);
    expect(restoreBody).toEqual({
      subject: '0001',
      name: 'safety-0.zip',
      overwrite_confirmed: true,
    });
    expect(onRestored).toHaveBeenCalled();
    expect(onNotify).toHaveBeenCalledWith(
      expect.stringContaining('恢复 3 个文件'),
      'success',
    );
    expect(document.body.textContent).toContain('已生成安全备份 safety-auto.zip');
    expect(statusCalls).toBeGreaterThanOrEqual(2);
    unmount();
  });

  it('keeps the dialog open with an error when restore fails', async () => {
    vi.stubGlobal(
      'fetch',
      vi.fn(async (input: RequestInfo | URL) => {
        const url = new URL(requestUrl(input), 'http://localhost');
        if (url.pathname === '/api/backup') {
          return mockResponse({
            ...baseStatus,
            backups: [
              { name: 'broken.zip', created_at: '2025-01-01T03:04:05Z', size_bytes: 1024 },
            ],
            last_backup: '2025-01-01T03:04:05Z',
          });
        }
        if (url.pathname === '/api/backup/restore') {
          return mockResponse({ error: 'zip 损坏或缺少 overwrite_confirmed' }, 400);
        }
        return mockResponse({});
      }),
    );
    const onRestored = vi.fn();
    const { unmount } = render(
      <BackupDialog subject="0001" onClose={vi.fn()} onRestored={onRestored} />,
    );
    await flush();
    click(findButton('恢复'));
    click(findButton('恢复并覆盖'));
    await flush();
    expect(onRestored).not.toHaveBeenCalled();
    expect(document.body.textContent).toContain('恢复失败');
    expect(document.body.textContent).toContain('zip 损坏或缺少 overwrite_confirmed');
    expect(findButton('关闭')).not.toBeNull();
    unmount();
  });
});

describe('ExportDialog QC report option', () => {
  it('renders five formats, includes the QC report, and exports it with confirmed flag', async () => {
    const onExport = vi.fn(async () => null);
    const onClose = vi.fn();
    const { unmount } = render(
      <ExportDialog
        subject="0001"
        onClose={onClose}
        onExport={onExport}
        onLoadSummary={vi.fn(async () => summary)}
      />,
    );
    await flush();
    const options = Array.from(document.querySelectorAll<HTMLButtonElement>('.export-option'));
    expect(options.length).toBe(5);
    const qcOption = options[4];
    expect(qcOption.textContent).toContain('质控报告 (HTML)');
    expect(qcOption.textContent).toContain('不应用“仅导出已确认记录”过滤');
    expect(qcOption.textContent).toContain('下载质控报告');

    click(document.querySelector('button[aria-label="仅导出已确认记录"]'));
    expect(document.body.textContent).toContain('“仅导出已确认记录”不作用于质控报告');
    click(qcOption);
    await flush();
    expect(onExport).toHaveBeenCalledWith('qc_report', true);
    expect(onClose).toHaveBeenCalled();
    unmount();
  });
});

describe('Titlebar backup access', () => {
  it('opens backup dialog from tools menu and shows an alert badge only when issues exist', () => {
    const onOpenBackup = vi.fn();
    const first = render(
      <Titlebar
        contextText="0001"
        onOpenBackup={onOpenBackup}
        backupIssueCount={3}
      />,
    );
    const trigger = document.querySelector<HTMLButtonElement>(
      'button[aria-haspopup="menu"]',
    );
    expect(trigger).not.toBeNull();
    expect(trigger?.getAttribute('aria-label')).toContain('备份与恢复（3 条提示）');
    expect(trigger?.querySelector('.titlebar-badge-alert')?.textContent).toBe('3');
    click(trigger);
    const item = document.querySelector<HTMLButtonElement>(
      '[role="menuitem"][aria-label="备份与恢复（3 条提示）"]',
    );
    expect(item).not.toBeNull();
    expect(item?.textContent).toContain('3 条提示');
    expect(item?.getAttribute('title')).toContain('3 条标注文件提示');
    click(item);
    expect(onOpenBackup).toHaveBeenCalled();
    first.unmount();

    const second = render(
      <Titlebar contextText="0001" onOpenBackup={onOpenBackup} backupIssueCount={0} />,
    );
    const trigger2 = document.querySelector<HTMLButtonElement>(
      'button[aria-haspopup="menu"]',
    );
    expect(trigger2).not.toBeNull();
    expect(document.querySelector('.titlebar-badge-alert')).toBeNull();
    click(trigger2);
    expect(
      document.querySelector('[role="menuitem"][aria-label="备份与恢复"]'),
    ).not.toBeNull();
    second.unmount();
  });
});
