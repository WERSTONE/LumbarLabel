import { useState, type FormEvent } from 'react';
import type { Measurement, MissingRecord, Vertebra } from '../api/types';
import { MISSING_REASONS, VISIBILITY_OPTIONS } from '../state';
import { Dropdown } from './Dropdown';
import { Modal } from './Modal';

interface MissingDialogProps {
  vertebra: Vertebra;
  record: MissingRecord | null;
  measurement: Measurement | null;
  onClose: () => void;
  onSubmit: (value: {
    reason: string;
    note: string;
    position: string;
    direction: string;
  }) => Promise<string | null>;
  onClear: () => Promise<string | null>;
}

const POSITION_OPTIONS = VISIBILITY_OPTIONS;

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
  const [error, setError] = useState<string | null>(null);

  const hasPartialFlags = Boolean(
    measurement &&
      ((measurement.position_status && measurement.position_status !== 'measured') ||
        (measurement.direction_status && measurement.direction_status !== 'measured')),
  );
  const canClear = Boolean(record) || hasPartialFlags;

  const handleSubmit = async (event: FormEvent) => {
    event.preventDefault();
    if (submitting) return;
    setSubmitting(true);
    setError(null);
    const result = await onSubmit({
      reason,
      note: note.trim(),
      position,
      direction,
    });
    setSubmitting(false);
    if (result) {
      setError(result);
      return;
    }
    onClose();
  };

  const handleClear = async () => {
    if (submitting) return;
    setSubmitting(true);
    setError(null);
    const result = await onClear();
    setSubmitting(false);
    if (result) {
      setError(result);
      return;
    }
    onClose();
  };

  return (
    <Modal
      title={`${vertebra} · 可见性与缺失`}
      onClose={onClose}
      closeDisabled={submitting}
      width={410}
    >
      <form className="dialog-form" onSubmit={handleSubmit}>
        <div className="dialog-intro">
          {position !== 'measured' && measurement ? (
            <p className="dialog-warning">
              位置设为“缺失/未尝试”会移除当前 {vertebra} 的测量，并保存缺失记录。
            </p>
          ) : position === 'measured' && direction !== 'measured' ? (
            <p className="dialog-warning">
              仅将方向设为缺失：保留轮廓与质心，隐藏方向箭头；可随时用“清除/恢复”还原。
            </p>
          ) : position === 'measured' && direction === 'measured' && !measurement ? (
            <p className="dialog-hint">
              当前没有 {vertebra} 的测量几何；标记为已测量前请先应用模板完成标注。
            </p>
          ) : (
            <p className="dialog-hint">
              记录 {vertebra} 在当前帧的位置/方向可见性；原因与备注会随标注保存。
            </p>
          )}
        </div>

        <div className="field-grid">
          <div className="field">
            <label className="field-label" htmlFor={`missing-position-${vertebra}`}>
              位置可见性
            </label>
            <Dropdown
              id={`missing-position-${vertebra}`}
              value={position}
              options={POSITION_OPTIONS}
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
              options={POSITION_OPTIONS}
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
              onClick={handleClear}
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
          <button type="submit" className="btn btn-primary" disabled={submitting}>
            {submitting ? '保存中…' : '保存'}
          </button>
        </div>
      </form>
    </Modal>
  );
}
