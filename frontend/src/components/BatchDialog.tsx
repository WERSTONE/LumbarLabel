import { useEffect, useId, useRef, useState, type FormEvent } from 'react';
import { safeErrorMessage } from '../api/client';
import type { BatchPreviewResponse, Vertebra } from '../api/types';
import {
  batchPreviewOverwrittenTotal,
  parseBatchCount,
} from '../lib/batchPreview';
import { BatchPreviewPanel } from './BatchPreviewPanel';
import { Dropdown } from './Dropdown';
import { Icon } from './Icons';
import { Modal } from './Modal';

interface BatchDialogProps {
  vertebra: Vertebra;
  repeatId?: string | null;
  defaultCount?: number;
  onPreview?: (
    count: number,
    allTemplates: boolean,
    overwriteDrafts: boolean,
  ) => Promise<BatchPreviewResponse>;
  onClose: () => void;
  onSubmit: (
    count: number,
    allTemplates: boolean,
    overwriteDrafts: boolean,
  ) => Promise<string | null>;
}

export function BatchDialog({
  vertebra,
  repeatId,
  defaultCount = 5,
  onPreview,
  onClose,
  onSubmit,
}: BatchDialogProps) {
  const [count, setCount] = useState(String(defaultCount));
  const [scope, setScope] = useState<'vertebra' | 'all'>('vertebra');
  const [overwriteDrafts, setOverwriteDrafts] = useState(false);
  const [submitting, setSubmitting] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [preview, setPreview] = useState<BatchPreviewResponse | null>(null);
  const [previewLoading, setPreviewLoading] = useState(false);
  const [previewError, setPreviewError] = useState<string | null>(null);
  const [previewNonce, setPreviewNonce] = useState(0);
  const onPreviewRef = useRef(onPreview);
  onPreviewRef.current = onPreview;
  const overwriteId = useId();
  const hasPreview = Boolean(onPreview);

  const parsedCount = parseBatchCount(count);
  const validationError = parsedCount.error ?? null;
  const countValue = parsedCount.value;

  useEffect(() => {
    if (!hasPreview || countValue === undefined) {
      setPreview(null);
      setPreviewLoading(false);
      setPreviewError(null);
      return;
    }
    let cancelled = false;
    setPreviewLoading(true);
    setPreviewError(null);
    void Promise.resolve()
      .then(() =>
        onPreviewRef.current?.(countValue, scope === 'all', overwriteDrafts),
      )
      .then((response) => {
        if (cancelled || !response) return;
        setPreview(response);
        setPreviewLoading(false);
      })
      .catch((previewFailure: unknown) => {
        if (cancelled) return;
        setPreview(null);
        setPreviewError(safeErrorMessage(previewFailure));
        setPreviewLoading(false);
      });
    return () => {
      cancelled = true;
    };
  }, [hasPreview, countValue, scope, overwriteDrafts, previewNonce]);

  const previewHasAction = preview
    ? preview.total_planned + batchPreviewOverwrittenTotal(preview) > 0
    : false;
  const previewBlocking =
    hasPreview &&
    (validationError !== null ||
      previewLoading ||
      Boolean(previewError) ||
      !preview ||
      !previewHasAction);
  const submitDisabled = submitting || previewBlocking;

  const handleSubmit = async (event: FormEvent) => {
    event.preventDefault();
    if (submitting || previewBlocking) return;
    if (countValue === undefined) {
      setError(validationError ?? '后续帧数需在 1–50 之间。');
      return;
    }
    setSubmitting(true);
    setError(null);
    const result = await onSubmit(
      countValue,
      scope === 'all',
      overwriteDrafts,
    );
    setSubmitting(false);
    if (result) {
      setError(result);
      return;
    }
    onClose();
  };

  return (
    <Modal
      title={`${vertebra} · 批量应用模板${repeatId ? `（盲标 ${repeatId}）` : ''}`}
      onClose={onClose}
      closeDisabled={submitting}
      width={430}
    >
      <form className="dialog-form" onSubmit={handleSubmit}>
        {repeatId ? (
          <div className="dialog-scope-banner">
            <Icon name="layers" size={14} />
            <span>盲标副本 {repeatId} · 仅在副本内生成草稿，不影响主标注</span>
          </div>
        ) : null}
        <p className="dialog-hint">
          从下一帧起生成草稿；跳过已有记录或缺失帧，已确认锚点间线性插值；可一次撤销。
        </p>
        <div className="field">
          <label className="field-label" htmlFor="batch-scope">
            应用范围
          </label>
          <Dropdown
            id="batch-scope"
            value={scope}
            options={[
              { value: 'vertebra', label: `当前椎体 ${vertebra}` },
              { value: 'all', label: '全部已有模板' },
            ]}
            onChange={(value) => {
              setScope(value as 'vertebra' | 'all');
              setError(null);
            }}
            ariaLabel="批量应用范围"
            className="field-dropdown"
            disabled={submitting}
          />
        </div>
        <div className="field">
          <label className="field-label" htmlFor="batch-count">
            后续帧数
          </label>
          <input
            id="batch-count"
            className="text-input"
            type="number"
            min={1}
            max={50}
            step={1}
            value={count}
            data-autofocus
            disabled={submitting}
            onChange={(event) => {
              setCount(event.target.value);
              setError(null);
            }}
          />
          {validationError ? (
            <span className="field-error" role="alert">
              {validationError}
            </span>
          ) : null}
        </div>
        <label className="batch-overwrite-row" htmlFor={overwriteId}>
          <input
            id={overwriteId}
            type="checkbox"
            checked={overwriteDrafts}
            disabled={submitting}
            onChange={(event) => {
              setOverwriteDrafts(event.target.checked);
              setError(null);
            }}
          />
          <span>覆盖已有草稿（已确认记录与缺失记录仍跳过）</span>
        </label>
        {hasPreview ? (
          <BatchPreviewPanel
            preview={preview}
            loading={previewLoading}
            error={previewError}
            onRetry={() => setPreviewNonce((value) => value + 1)}
          />
        ) : null}
        {error ? (
          <div className="dialog-error" role="alert">
            {error}
          </div>
        ) : null}
        <div className="modal-actions">
          <span className="modal-actions-spacer" />
          <button type="button" className="btn" disabled={submitting} onClick={onClose}>
            取消
          </button>
          <button
            type="submit"
            className="btn btn-primary"
            aria-busy={submitting}
            disabled={submitDisabled}
          >
            {submitting ? '生成中…' : '生成草稿'}
          </button>
        </div>
      </form>
    </Modal>
  );
}
