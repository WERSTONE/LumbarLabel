import {
  useEffect,
  useRef,
  useState,
  type FormEvent,
  type KeyboardEvent,
} from 'react';
import type {
  AgentJobRequest,
  AgentJobSnapshot,
  Measurement,
  Vertebra,
} from '../api/types';
import { isLlmSource } from '../lib/agentProcess';
import { Icon } from './Icons';

export interface SelectionComposerProps {
  subject: string | null;
  series: string | null;
  frame: string | null;
  activeRepeat: string | null;
  vertebra: Vertebra;
  measurement: Measurement | null;
  /** Any currently running agent job (queued/running), used to lock sending. */
  runningJob?: AgentJobSnapshot | null;
  starting?: boolean;
  onSend: (request: AgentJobRequest) => Promise<string | null>;
}

function sameAdjustTarget(
  job: AgentJobSnapshot | null | undefined,
  scope: {
    subject: string | null;
    series: string | null;
    frame: string | null;
    vertebra: Vertebra;
    activeRepeat: string | null;
  },
): boolean {
  if (!job || job.task !== 'adjust_annotation') return false;
  if (job.status !== 'queued' && job.status !== 'running') return false;
  return (
    job.subject === scope.subject &&
    job.series === scope.series &&
    job.frame === scope.frame &&
    job.vertebra === scope.vertebra &&
    (job.repeat ?? null) === (scope.activeRepeat ?? null)
  );
}

/**
 * Floating capsule composer anchored near the selected measurement. Only AI
 * drafts can be adjusted; confirmed / manual records show a locked capsule.
 */
export function SelectionComposer({
  subject,
  series,
  frame,
  activeRepeat,
  vertebra,
  measurement,
  runningJob = null,
  starting = false,
  onSend,
}: SelectionComposerProps) {
  const [instruction, setInstruction] = useState('');
  const [submitting, setSubmitting] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const inputRef = useRef<HTMLInputElement>(null);
  const mountedRef = useRef(true);

  useEffect(() => {
    mountedRef.current = true;
    return () => {
      mountedRef.current = false;
    };
  }, []);

  if (!measurement) return null;

  const editable =
    measurement.review_state === 'draft' && isLlmSource(measurement.source);
  const running = Boolean(
    runningJob &&
      (runningJob.status === 'queued' || runningJob.status === 'running'),
  );
  const targetRunning = sameAdjustTarget(runningJob, {
    subject,
    series,
    frame,
    vertebra,
    activeRepeat,
  });
  const otherJobRunning = running && !targetRunning;
  const busy = submitting || starting;

  if (!editable) {
    const reason =
      measurement.review_state !== 'draft'
        ? '已确认，AI 不可覆盖'
        : '人工草稿，AI 不可覆盖';
    return (
      <div
        className="selection-composer is-locked"
        role="note"
        aria-label={`${vertebra}：${reason}`}
      >
        <span className="selection-composer-lock" aria-hidden="true">
          <Icon name="lock" size={12} />
        </span>
        <span className="selection-composer-locked-text">{reason}</span>
      </div>
    );
  }

  if (targetRunning) {
    const paused = Boolean(runningJob?.paused) && runningJob?.pause_pending !== true;
    const pausing = Boolean(runningJob?.pause_pending);
    const text = paused
      ? `AI 已暂停 · ${vertebra}`
      : pausing
        ? `AI 暂停中 · ${vertebra}`
        : `AI 正在调整 ${vertebra}…`;
    return (
      <div
        className={`selection-composer is-running${paused ? ' is-paused' : ''}`}
        role="status"
        aria-live="polite"
        aria-label={text}
      >
        {paused ? (
          <span className="selection-composer-pause-dot" aria-hidden="true" />
        ) : (
          <span className="spinner spinner-sm" aria-hidden="true" />
        )}
        <span className="selection-composer-running-text">{text}</span>
      </div>
    );
  }

  const trimmed = instruction.trim();
  const disabled = busy || otherJobRunning || !trimmed;

  const submit = async () => {
    if (submitting) return;
    if (starting || otherJobRunning) {
      setError('已有 AI 助手任务正在运行');
      return;
    }
    if (!trimmed) return;
    if (!subject || !series || !frame) {
      setError('请先选择对象、序列和帧');
      return;
    }
    setSubmitting(true);
    setError(null);
    try {
      const result = await onSend({
        subject,
        series,
        frame,
        task: 'adjust_annotation',
        vertebra,
        instruction: trimmed,
        repeat: activeRepeat ?? undefined,
      });
      if (!mountedRef.current) return;
      if (result) {
        setError(result);
      } else {
        setInstruction('');
        setError(null);
      }
    } catch (cause) {
      if (!mountedRef.current) return;
      setError(cause instanceof Error && cause.message ? cause.message : '发送失败');
    } finally {
      if (mountedRef.current) setSubmitting(false);
    }
  };

  const handleSubmit = (event: FormEvent<HTMLFormElement>) => {
    event.preventDefault();
    void submit();
  };

  const handleKeyDown = (event: KeyboardEvent<HTMLInputElement>) => {
    if (event.key === 'Escape') {
      event.preventDefault();
      event.stopPropagation();
      if (submitting) return;
      setInstruction('');
      setError(null);
      inputRef.current?.blur();
      return;
    }
    if (event.key === 'Enter') {
      if (event.nativeEvent.isComposing || event.keyCode === 229) return;
      if (event.shiftKey) {
        event.preventDefault();
        return;
      }
      event.preventDefault();
      void submit();
    }
  };

  const placeholder = otherJobRunning
    ? '已有 AI 任务运行中…'
    : `告诉 AI 如何调整 ${vertebra}…`;

  return (
    <form
      className="selection-composer is-editable"
      role="group"
      aria-label={`AI 调整 ${vertebra}`}
      onSubmit={handleSubmit}
    >
      <div className="selection-composer-row">
        <input
          ref={inputRef}
          className="selection-composer-input"
          type="text"
          value={instruction}
          aria-label={`告诉 AI 如何调整 ${vertebra}`}
          placeholder={placeholder}
          title={otherJobRunning ? '已有 AI 任务运行中，完成后再调整' : placeholder}
          autoComplete="off"
          spellCheck={false}
          disabled={submitting}
          onChange={(event) => {
            setInstruction(event.target.value);
            if (error) setError(null);
          }}
          onKeyDown={handleKeyDown}
        />
        <button
          type="submit"
          className="selection-composer-send"
          aria-label={`发送 ${vertebra} 调整说明`}
          title={
            submitting
              ? '正在发送…'
              : otherJobRunning
                ? '已有 AI 任务运行中'
                : !trimmed
                  ? '请输入调整说明'
                  : `发送给 AI 调整 ${vertebra}`
          }
          disabled={disabled}
        >
          {busy ? (
            <span className="spinner spinner-sm" aria-hidden="true" />
          ) : (
            <Icon name="send" size={14} />
          )}
        </button>
      </div>
      {otherJobRunning && !error ? (
        <div className="selection-composer-hint" role="status">
          已有 AI 任务运行中，完成后再调整
        </div>
      ) : null}
      {error ? (
        <div className="selection-composer-error" role="alert">
          <Icon name="alert" size={12} />
          <span>{error}</span>
        </div>
      ) : null}
    </form>
  );
}
