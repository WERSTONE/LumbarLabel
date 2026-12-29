import { Icon } from './Icons';
import {
  scanStatsText,
  scanSummaryText,
  type RootScanState,
} from '../dataRootOnboarding';

interface DataRootScanStatusProps {
  state: RootScanState;
  onRetry?: () => void;
  retryLabel?: string;
  alwaysShowRetry?: boolean;
  variant?: 'onboarding' | 'settings';
  className?: string;
}

export function DataRootScanStatus({
  state,
  onRetry,
  retryLabel = '重试',
  alwaysShowRetry = false,
  variant = 'onboarding',
  className = '',
}: DataRootScanStatusProps) {
  if (state.status === 'idle') return null;
  if (state.status === 'loading') {
    return (
      <div className={`data-root-scan is-loading ${className}`.trim()} role="status">
        <span className="spinner spinner-sm" />
        <span>正在只读扫描数据目录…</span>
      </div>
    );
  }
  if (state.status === 'error') {
    return (
      <div className={`data-root-scan is-error ${className}`.trim()}>
        <span role="alert" className="data-root-scan-error">
          <Icon name="alert" size={13} />
          <span>{state.error ?? '扫描失败'}</span>
        </span>
        {onRetry ? (
          <button type="button" className="btn btn-xs" onClick={onRetry}>
            <Icon name="refresh" size={12} /> {retryLabel}
          </button>
        ) : null}
      </div>
    );
  }
  const scan = state.scan;
  return (
    <div className={`data-root-scan is-ready ${className}`.trim()} aria-live="polite">
      <span className="data-root-scan-summary">
        <Icon name="check" size={13} />
        <span>
          {scan
            ? variant === 'settings'
              ? scanStatsText(scan)
              : scanSummaryText(scan)
            : '扫描完成'}
        </span>
      </span>
      {onRetry && alwaysShowRetry ? (
        <button type="button" className="btn btn-xs" onClick={onRetry}>
          <Icon name="refresh" size={12} /> {retryLabel}
        </button>
      ) : null}
    </div>
  );
}
