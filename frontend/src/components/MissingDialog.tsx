import { useState, type FormEvent } from 'react';
import type { Measurement, MissingRecord, Vertebra } from '../api/types';
import { MISSING_REASONS } from '../state';
import { Dropdown } from './Dropdown';
import { Modal } from './Modal';

interface MissingDialogProps {
  vertebra: Vertebra;
  record: MissingRecord | null;
  measurement: Measurement | null;
  onClose: () => void;
  onSubmit: (value: { reason: string; note: string }) => Promise<string | null>;
  onClear: () => Promise<string | null>;
}

export function MissingDialog({
  vertebra,
  record,
  measurement,
  onClose,
  onSubmit,
  onClear,
}: MissingDialogProps) {
  const [reason, setReason] = useState(
    record?.reason ?? measurement?.missing_reason ?? 'occluded',
  );
  const [note, setNote] = useState(record?.note ?? '');
  const [submitting, setSubmitting] = useState(false);
  const [error, setError] = useState<string | null>(null);

  const handleSubmit = async (event: FormEvent) => {
    event.preventDefault();
    if (submitting) return;
    setSubmitting(true);
    setError(null);
    const result = await onSubmit({ reason, note: note.trim() });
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
      title={`${vertebra} · 标记缺失`}
      onClose={onClose}
      closeDisabled={submitting}
      width={390}
    >
      <form className="dialog-form" onSubmit={handleSubmit}>
        <div className="dialog-intro">
          {measurement ? (
            <p className="dialog-warning">
              当前帧已有 {vertebra} 的测量（
              {measurement.review_state === 'draft' ? '草稿' : '已确认'}）。标记缺失会移除该测量并保存缺失记录。
            </p>
          ) : (
            <p className="dialog-hint">
              将 {vertebra} 在当前帧记录为缺失；原因与备注会随标注一起保存。
            </p>
          )}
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
            dataAutofocus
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
          {record ? (
            <button
              type="button"
              className="btn btn-danger modal-action-left"
              disabled={submitting}
              title="移除该椎体的缺失记录"
              onClick={handleClear}
            >
              清除缺失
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
            {submitting ? '保存中…' : '标记缺失'}
          </button>
        </div>
      </form>
    </Modal>
  );
}
