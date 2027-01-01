import { useEffect, useRef, useState } from 'react';
import { Icon } from '../Icons';

export function AgentRunningControls({
  paused,
  pausePending = false,
  cancelRequested,
  onPause,
  onResume,
  onCancel,
  onTakeover,
  stopLabel = '停止',
  stopBusyLabel = '停止中',
  small = false,
}: {
  paused: boolean;
  pausePending?: boolean;
  cancelRequested: boolean;
  onPause?: () => void | Promise<unknown>;
  onResume?: () => void | Promise<unknown>;
  onCancel: () => void;
  onTakeover?: () => void;
  stopLabel?: string;
  stopBusyLabel?: string;
  small?: boolean;
}) {
  const [localPending, setLocalPending] = useState(false);
  const mountedRef = useRef(true);
  useEffect(() => {
    mountedRef.current = true;
    return () => {
      mountedRef.current = false;
    };
  }, []);
  const pausedConfirmed = paused && pausePending !== true;
  const pausing = (Boolean(pausePending) || localPending) && !pausedConfirmed;
  const pauseAction = pausedConfirmed ? onResume : onPause;
  const runAction = (action?: () => void | Promise<unknown>) => {
    if (!action || pausing) return;
    const result = action();
    if (result && typeof (result as PromiseLike<unknown>).then === 'function') {
      setLocalPending(true);
      Promise.resolve(result).finally(() => {
        if (mountedRef.current) setLocalPending(false);
      });
    }
  };
  const sizeClass = small ? 'btn btn-xs' : 'btn agent-control-btn';
  const stopClass = small ? 'btn btn-xs' : 'btn agent-run-btn';
  return (
    <span className={`agent-running-actions${small ? ' is-small' : ''}`}>
      {pauseAction ? (
        <button
          type="button"
          className={`${sizeClass}${small ? '' : ' agent-pause-btn'}${
            pausing ? ' is-pausing' : ''
          }`}
          disabled={cancelRequested || pausing}
          title={
            pausing
              ? '正在等待当前步骤结束并暂停'
              : pausedConfirmed
                ? '继续 AI 任务'
                : '暂停 AI 任务'
          }
          onClick={() => runAction(pauseAction)}
        >
          {pausing ? '暂停中…' : pausedConfirmed ? '继续' : '暂停'}
        </button>
      ) : null}
      <button
        type="button"
        className={stopClass}
        disabled={cancelRequested}
        onClick={onCancel}
      >
        {!small ? <Icon name="stop" size={12} /> : null}
        {cancelRequested ? stopBusyLabel : stopLabel}
      </button>
      {onTakeover ? (
        <button
          type="button"
          className={`${sizeClass}${small ? '' : ' agent-takeover-btn'}`}
          onClick={onTakeover}
        >
          {!small ? <Icon name="target" size={12} /> : null}
          接管
        </button>
      ) : null}
    </span>
  );
}
