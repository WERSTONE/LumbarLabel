// Idle prefetch for lazy dialogs and the AI assistant panel. Loads are cached
// and never reject so an offline/CDN hiccup cannot surface as an unhandled
// rejection; opening the dialog still retries through React.lazy.

const preloaded = new Map<string, Promise<unknown>>();

function preloadOnce(key: string, loader: () => Promise<unknown>): Promise<unknown> {
  const existing = preloaded.get(key);
  if (existing) return existing;
  let task: Promise<unknown>;
  try {
    task = loader().catch(() => undefined);
  } catch {
    task = Promise.resolve(undefined);
  }
  preloaded.set(key, task);
  return task;
}

export function preloadSettingsDialog(): Promise<unknown> {
  return preloadOnce('settings', () => import('../components/SettingsDialog'));
}

export function preloadMcpConfigDialog(): Promise<unknown> {
  return preloadOnce('mcpConfig', () => import('../components/McpConfigDialog'));
}

export function preloadHistoryDialog(): Promise<unknown> {
  return preloadOnce('history', () => import('../components/HistoryDialog'));
}

export function preloadReviewQueueDialog(): Promise<unknown> {
  return preloadOnce('reviewQueue', () => import('../components/ReviewQueueDialog'));
}

export function preloadExportDialog(): Promise<unknown> {
  return preloadOnce('export', () => import('../components/ExportDialog'));
}

export function preloadQcDialog(): Promise<unknown> {
  return preloadOnce('qc', () => import('../components/QcDialog'));
}

export function preloadCurveDashboardDialog(): Promise<unknown> {
  return preloadOnce('curves', () => import('../components/CurveDashboardDialog'));
}

export function preloadTemplateImportDialog(): Promise<unknown> {
  return preloadOnce('templateImport', () => import('../components/TemplateImportDialog'));
}

export function preloadBackupDialog(): Promise<unknown> {
  return preloadOnce('backup', () => import('../components/BackupDialog'));
}

export function preloadBranchesDialog(): Promise<unknown> {
  return preloadOnce('branches', () => import('../components/BranchesDialog'));
}

export function preloadRepeatDialogs(): Promise<unknown> {
  return preloadOnce('repeats', () => import('../components/RepeatDialogs'));
}

export function preloadAgentPanel(): Promise<unknown> {
  return preloadOnce('agentPanel', () => import('../components/AgentPanel'));
}

export function preloadDeferredChunks(): Promise<unknown> {
  return Promise.all([
    preloadSettingsDialog(),
    preloadMcpConfigDialog(),
    preloadHistoryDialog(),
    preloadReviewQueueDialog(),
    preloadExportDialog(),
    preloadQcDialog(),
    preloadCurveDashboardDialog(),
    preloadTemplateImportDialog(),
    preloadBackupDialog(),
    preloadBranchesDialog(),
    preloadRepeatDialogs(),
    preloadAgentPanel(),
  ]);
}

interface IdleWindow {
  requestIdleCallback?: (
    callback: () => void,
    options?: { timeout?: number },
  ) => number;
  cancelIdleCallback?: (handle: number) => void;
}

export function scheduleIdlePreload(): () => void {
  if (typeof window === 'undefined') return () => undefined;
  const idleWindow = window as unknown as IdleWindow;
  let cancelled = false;
  const run = () => {
    if (cancelled) return;
    void preloadDeferredChunks();
  };
  if (
    typeof idleWindow.requestIdleCallback === 'function' &&
    typeof idleWindow.cancelIdleCallback === 'function'
  ) {
    const handle = idleWindow.requestIdleCallback(run, { timeout: 2000 });
    return () => {
      cancelled = true;
      idleWindow.cancelIdleCallback?.(handle);
    };
  }
  const timer = window.setTimeout(run, 400);
  return () => {
    cancelled = true;
    window.clearTimeout(timer);
  };
}
