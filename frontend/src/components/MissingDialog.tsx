import { useRef, useState, type FormEvent } from 'react';
import type { Measurement, MissingRecord, ReviewState, Vertebra } from '../api/types';
import {
  DIRECTION_VISIBILITY_OPTIONS,
  MISSING_REASONS,
  POSITION_VISIBILITY_OPTIONS,
} from '../state';
import { ConfirmDialog } from './ConfirmDialog';
import { Dropdown } from './Dropdown';
import { Modal } from './Modal';

interface MissingDialogProps {
  vertebra: Vertebra;
  record: MissingRecord | null;
  measurement: Measurement | null;
  onClose: () => void;
  onSubmit: (
    value: {
      reason: string;
      note: string;
      position: string;
      direction: string;
    },
    options: { reviewState: ReviewState; overwriteConfirmed: boolean },
  ) => Promise<string | null>;
  onClear: (overwriteConfirmed: boolean) => Promise<string | null>;
}


type PendingAction =
  | { kind: 'submit'; reviewState: ReviewState }
  | { kind: 'clear' }
  | null;

export function MissingDialog({
  vertebra,
  record,
  measurement,
  onClose,
  onSubmit,
  onClear,
}: MissingDialogProps) {
  const initialPosition =
    record?.position ??
    measurement?.position_status ??
    'missing';
  const initialDirection =
    record?.direction ??
    measurement?.direction_status ??
    'missing';
  const [position, setPosition] = useState(initialPosition);
  const [direction, setDirection] = useState(initialDirection);
  const [reason, setReason] = useState(
    record?.reason ?? measurement?.missing_reason ?? 'occluded',
  );
  const [note, setNote] = useState(record?.note ?? measurement?.missing_note ?? '');
  const [submitting, setSubmitting] = useState(false);
  const submittingRef = useRef(false);
  const [error, setError] = useState<string | null>(null);
  const [pending, setPending] = useState<PendingAction>(null);

  const existingConfirmed =
    record?.review_state === 'confirmed' ||
    measurement?.review_state === 'confirmed';
  const hasPartialFlags = Boolean(
    measurement &&
      ((measurement.position_status && measurement.position_status !== 'measured') ||
        (measurement.direction_status && measurement.direction_status !== 'measured')),
  );
  const canClear = Boolean(record) || hasPartialFlags;

  const performSubmit = async (reviewState: ReviewState, overwriteConfirmed: boolean) => {
    if (submittingRef.current) return;
    submittingRef.current = true;
    setSubmitting(true);
    setError(null);
    const result = await onSubmit(
      {
        reason,
        note: note.trim(),
        position,
        direction,
      },
      { reviewState, overwriteConfirmed },
    );
    submittingRef.current = false;
    setSubmitting(false);
    setPending(null);
    if (result) {
      setError(result);
      return;
    }
    onClose();
  };

  const performClear = async (overwriteConfirmed: boolean) => {
    if (submittingRef.current) return;
    submittingRef.current = true;
    setSubmitting(true);
    setError(null);
    const result = await onClear(overwriteConfirmed);
    submittingRef.current = false;
    setSubmitting(false);
    setPending(null);
    if (result) {
      setError(result);
      return;
    }
    onClose();
  };

  const attemptSubmit = async (reviewState: ReviewState) => {
    if (submitting) return;
    if (existingConfirmed) {
      setPending({ kind: 'submit', reviewState });
      return;
    }
    await performSubmit(reviewState, false);
  };

  const attemptClear = async () => {
    if (submitting) return;
    if (existingConfirmed) {
      setPending({ kind: 'clear' });
      return;
    }
    await performClear(false);
  };

  const handleSubmit = (event: FormEvent) => {
    event.preventDefault();
    void attemptSubmit('confirmed');
  };

  return (
    <>
      <Modal
        title={`${vertebra} · 可见性与缺失`}
        onClose={onClose}
        closeDisabled={submitting}
        width={410}
        className="missing-modal"
      >
        <form className="dialog-form" onSubmit={handleSubmit}>
          {existingConfirmed ? (
            <div className="dialog-intro">
              <p
                className="dialog-warning"
                title="保存或清除前会再次确认，不会自动覆盖已确认内容"
              >
                已有已确认记录；保存或清除前会再次确认，不会自动改写。
              </p>
            </div>
          ) : null}
          {position !== 'measured' && measurement ? (
            <div className="dialog-intro">
              <p
                className="dialog-warning"
                title={`将移除当前 ${vertebra} 的标注轮廓并保存缺失记录`}
              >
                设为“整椎缺失/未评估”会移除 {vertebra} 轮廓并保存缺失记录。
              </p>
            </div>
          ) : position === 'measured' && direction !== 'measured' ? (
            <div className="dialog-intro">
              <p
                className="dialog-warning"
                title="保留轮廓与质心，仅隐藏方向箭头；可用“清除/恢复”还原"
              >
                仅隐藏方向箭头，保留轮廓与质心；可随时清除恢复。
              </p>
            </div>
          ) : position === 'measured' && direction === 'measured' && !measurement ? (
            <div className="dialog-intro">
              <p className="dialog-hint">
                当前无 {vertebra} 轮廓；请先应用模板。
              </p>
            </div>
          ) : null}

          <div className="field-grid">
            <div className="field">
              <label className="field-label" htmlFor={`missing-position-${vertebra}`}>
                位置可见性
              </label>
              <Dropdown
                id={`missing-position-${vertebra}`}
                value={position}
                options={POSITION_VISIBILITY_OPTIONS}
                onChange={setPosition}
                ariaLabel="位置可见性"
                className="field-dropdown"
                disabled={submitting}
                dataAutofocus
              />
            </div>
            <div className="field">
              <label className="field-label" htmlFor={`missing-direction-${vertebra}`}>
                方向可见性
              </label>
              <Dropdown
                id={`missing-direction-${vertebra}`}
                value={direction}
                options={DIRECTION_VISIBILITY_OPTIONS}
                onChange={setDirection}
                ariaLabel="方向可见性"
                className="field-dropdown"
                disabled={submitting}
              />
            </div>
          </div>

          <div className="field">
            <label className="field-label" htmlFor={`missing-reason-${vertebra}`}>
              原因
            </label>
            <Dropdown
              id={`missing-reason-${vertebra}`}
              value={reason}
              options={MISSING_REASONS}
              onChange={setReason}
              ariaLabel="缺失原因"
              className="field-dropdown"
              disabled={submitting}
            />
          </div>

          <div className="field">
            <label className="field-label" htmlFor={`missing-note-${vertebra}`}>
              备注（可选）
            </label>
            <textarea
              id={`missing-note-${vertebra}`}
              className="text-input dialog-textarea"
              value={note}
              rows={2}
              maxLength={240}
              placeholder="如：与 L3 重叠、图像截断"
              disabled={submitting}
              onChange={(event) => setNote(event.target.value)}
            />
          </div>

          <p className="dialog-hint">
            “保存草稿”可稍后在待复核队列中确认。
          </p>

          {error ? (
            <div className="dialog-error" role="alert">
              {error}
            </div>
          ) : null}

          <div className="modal-actions">
            {canClear ? (
              <button
                type="button"
                className="btn modal-action-left"
                disabled={submitting}
                title="清除缺失记录并恢复为已测量"
                onClick={() => void attemptClear()}
              >
                清除 / 恢复
              </button>
            ) : null}
            <span className="modal-actions-spacer" />
            <button
              type="button"
              className="btn"
              disabled={submitting}
              onClick={onClose}
            >
              取消
            </button>
            <button
              type="button"
              className="btn"
              disabled={submitting}
              onClick={() => void attemptSubmit('draft')}
            >
              {submitting ? '保存中…' : '保存草稿'}
            </button>
            <button type="submit" className="btn btn-primary" disabled={submitting}>
              {submitting ? '保存中…' : '确认'}
            </button>
          </div>
        </form>
      </Modal>
      {pending ? (
        <ConfirmDialog
          title={
            pending.kind === 'clear'
              ? `清除 ${vertebra} 已确认记录？`
              : `覆盖 ${vertebra} 已确认记录？`
          }
          message={
            pending.kind === 'clear'
              ? `将清除 ${vertebra} 已确认的缺失/可见性状态并恢复为已测量；可用撤销恢复。`
              : pending.reviewState === 'draft'
                ? `将以草稿覆盖 ${vertebra} 已确认记录，确认状态改为草稿；可用撤销恢复。`
                : `将覆盖 ${vertebra} 已确认记录并保存为已确认；可用撤销恢复。`
          }
          confirmLabel={pending.kind === 'clear' ? '确认清除' : '确认覆盖'}
          danger={pending.kind === 'clear'}
          onCancel={() => {
            if (submittingRef.current) return;
            setPending(null);
          }}
          onConfirm={() => {
            const action = pending;
            if (!action || submittingRef.current) return;
            setPending(null);
            if (action.kind === 'clear') {
              void performClear(true);
            } else {
              void performSubmit(action.reviewState, true);
            }
          }}
        />
      ) : null}
    </>
  );
}
