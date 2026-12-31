export interface AgentLiveBarProps {
  statusLabel: string;
  paused?: boolean;
  pausing?: boolean;
  frame?: string | null;
  summary: string;
  canViewFrame?: boolean;
  onViewFrame?: () => void;
  onPause?: () => void;
  onResume?: () => void;
  pauseDisabled?: boolean;
  pausePending?: boolean;
  onTakeover?: () => void;
}

/**
 * Floating canvas status bar for a live agent run. Kept as a dedicated
 * component so flex/ellipsis structure stays stable across wide/narrow
 * viewports and can be covered by jsdom tests.
 */
export function AgentLiveBar({
  statusLabel,
  paused = false,
  pausing = false,
  frame = null,
  summary,
  canViewFrame = false,
  onViewFrame,
  onPause,
  onResume,
  pauseDisabled = false,
  pausePending = false,
  onTakeover,
}: AgentLiveBarProps) {
  return (
    <div
      className="agent-live-bar"
      role="status"
      aria-live="polite"
      aria-label={`AI 状态：${statusLabel}`}
    >
      <span
        className={`agent-live-status${paused ? ' is-paused' : ''}${
          pausing ? ' is-pausing' : ''
        }`}
      >
        <span className="agent-live-dot" aria-hidden="true" />
        <span className="agent-live-label">{statusLabel}</span>
      </span>
      {frame ? (
        <span className="agent-live-frame" title={frame}>
          {frame}
        </span>
      ) : null}
      <span
        className="agent-live-summary"
        title={frame ? `${frame} · ${summary}` : summary}
      >
        {summary}
      </span>
      <span className="agent-live-actions">
        {canViewFrame && onViewFrame ? (
          <button
            type="button"
            className="btn btn-xs"
            onClick={onViewFrame}
          >
            查看
          </button>
        ) : null}
        {paused ? (
          <button
            type="button"
            className="btn btn-xs agent-live-pause-btn"
            onClick={onResume}
            disabled={pauseDisabled}
            title="继续 AI 任务"
          >
            继续
          </button>
        ) : (
          <button
            type="button"
            className="btn btn-xs agent-live-pause-btn"
            onClick={onPause}
            disabled={pauseDisabled}
            title={
              pausePending
                ? '正在等待当前步骤结束并暂停'
                : '暂停 AI 任务'
            }
          >
            {pausePending ? '暂停中…' : '暂停'}
          </button>
        )}
        {onTakeover ? (
          <button
            type="button"
            className="btn btn-xs"
            onClick={onTakeover}
          >
            接管
          </button>
        ) : null}
      </span>
    </div>
  );
}
