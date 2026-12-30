import type { ToastTone } from '../hooks/appState/helpers';
import { useDataRootOnboarding } from '../hooks/useDataRootOnboarding';
import { scanObjectHint } from '../dataRootOnboarding';
import { DataRootScanStatus } from './DataRootScanStatus';
import { EmptyCard } from './EmptyState';
import { Icon } from './Icons';

interface DataRootOnboardingProps {
  dataRoot: string | null;
  recentRoots: string[];
  onChangeDataRoot: (path: string) => Promise<void>;
  onRefresh: () => void | Promise<void>;
  onRecordRecentRoot: (root: string) => void;
  showToast: (message: string, tone?: ToastTone) => void;
}

export function DataRootOnboarding({
  dataRoot,
  recentRoots,
  onChangeDataRoot,
  onRefresh,
  onRecordRecentRoot,
  showToast,
}: DataRootOnboardingProps) {
  const {
    scanState,
    retryScan,
    pendingRoot,
    usingPending,
    chooseDataRoot,
    scanCandidateRoot,
    cancelPendingRoot,
    usePendingRoot,
    copyDataRoot,
  } = useDataRootOnboarding({
    dataRoot,
    onChangeDataRoot,
    onRefresh,
    onRecordRecentRoot,
    showToast,
  });

  const currentScan = scanState.status === 'ready' ? scanState.scan : undefined;
  const pendingScan = pendingRoot?.status === 'ready' ? pendingRoot.scan : undefined;
  const currentEmpty = Boolean(currentScan && currentScan.subject_count === 0);
  const otherRecentRoots = recentRoots.filter((root) => root !== dataRoot);
  const busy = usingPending;

  return (
    <EmptyCard
      icon="folder"
      title="未找到标注对象"
      message={
        pendingRoot?.status === 'ready'
          ? '扫描到可用数据目录，确认后才会切换。'
          : '数据目录中没有找到包含图像的采集对象。'
      }
      hint={
        <div className="empty-hint-block data-root-onboarding">
          <div className="data-root-section">
            <div className="data-root-section-label">当前数据目录</div>
            <code className="code-block" title={dataRoot ?? undefined}>
              {dataRoot ?? '—'}
            </code>
            <DataRootScanStatus state={scanState} onRetry={retryScan} retryLabel="重试扫描" />
            {currentScan && currentScan.subject_count === 0 ? (
              <div className="data-root-empty-hint">{scanObjectHint(dataRoot)}</div>
            ) : null}
          </div>

          {!pendingRoot && otherRecentRoots.length > 0 ? (
            <div className="data-root-section">
              <div className="data-root-section-label">最近使用</div>
              <div className="recent-root-list">
                {otherRecentRoots.map((root) => (
                  <button
                    key={root}
                    type="button"
                    className="recent-root-btn"
                    title={`扫描并选择 ${root}`}
                    onClick={() => void scanCandidateRoot(root)}
                  >
                    <Icon name="folder" size={12} />
                    <span>{root}</span>
                  </button>
                ))}
              </div>
            </div>
          ) : null}

          {pendingRoot ? (
            <div
              className={`data-root-pending is-${pendingRoot.status}`}
              role={pendingRoot.status === 'invalid' ? 'alert' : 'group'}
              aria-label="待用数据目录"
            >
              {pendingRoot.status === 'scanning' ? (
                <>
                  <span className="spinner spinner-sm" />
                  <span className="data-root-pending-text">
                    正在只读扫描 {pendingRoot.path}…
                  </span>
                </>
              ) : null}
              {pendingRoot.status === 'invalid' ? (
                <>
                  <div className="data-root-pending-head">
                    <Icon name="alert" size={14} />
                    <span>无法使用此目录</span>
                  </div>
                  <code className="code-block" title={pendingRoot.path}>
                    {pendingRoot.path}
                  </code>
                  <div className="data-root-pending-error">{pendingRoot.error}</div>
                  <div className="data-root-pending-note">
                    目录不会被切换，请重新选择或取消。
                  </div>
                </>
              ) : null}
              {pendingRoot.status === 'ready' ? (
                <>
                  <div className="data-root-pending-head">
                    <Icon name="check" size={14} />
                    <span>待用数据目录</span>
                  </div>
                  <code className="code-block" title={pendingRoot.path}>
                    {pendingRoot.path}
                  </code>
                  <DataRootScanStatus state={{ status: 'ready', scan: pendingRoot.scan }} />
                  {pendingScan && pendingScan.subject_count === 0 ? (
                    <div className="data-root-empty-hint">
                      {scanObjectHint(pendingRoot.path)}
                    </div>
                  ) : null}
                  <div className="data-root-pending-note">
                    “使用此数据目录”确认后才会切换，并自动记住该目录。
                  </div>
                </>
              ) : null}
            </div>
          ) : (
            <div className="data-root-guide">
              {currentEmpty
                ? '或选择其他已有数据目录。目录选择会自动记住，下次启动继续使用。'
                : `${scanObjectHint(dataRoot)} 或选择已有数据目录；目录选择会自动记住，下次启动继续使用。`}
            </div>
          )}
        </div>
      }
      actions={
        pendingRoot?.status === 'scanning' ? (
          <button type="button" className="btn" onClick={cancelPendingRoot}>
            取消
          </button>
        ) : pendingRoot?.status === 'invalid' ? (
          <>
            <button
              type="button"
              className="btn btn-primary"
              onClick={() => void chooseDataRoot()}
            >
              <Icon name="folder" size={15} /> 重新选择
            </button>
            <button type="button" className="btn" onClick={cancelPendingRoot}>
              取消
            </button>
          </>
        ) : pendingRoot?.status === 'ready' ? (
          <>
            <button
              type="button"
              className="btn btn-primary"
              disabled={busy}
              onClick={() => void usePendingRoot()}
            >
              {busy ? <span className="spinner spinner-sm" /> : null}
              {busy ? '切换中…' : '使用此数据目录'}
            </button>
            <button
              type="button"
              className="btn"
              disabled={busy}
              onClick={() => void chooseDataRoot()}
            >
              重新选择
            </button>
            <button
              type="button"
              className="btn"
              disabled={busy}
              onClick={cancelPendingRoot}
            >
              取消
            </button>
          </>
        ) : (
          <>
            <button
              type="button"
              className="btn btn-primary"
              onClick={() => void chooseDataRoot()}
            >
              <Icon name="folder" size={15} /> 选择数据目录
            </button>
            <button
              type="button"
              className="btn"
              onClick={() => void onRefresh()}
            >
              <Icon name="refresh" size={15} /> 刷新
            </button>
            <button
              type="button"
              className="btn"
              disabled={!dataRoot}
              title={dataRoot ? `复制数据目录路径：${dataRoot}` : undefined}
              onClick={() => void copyDataRoot()}
            >
              复制路径
            </button>
          </>
        )
      }
    />
  );
}
