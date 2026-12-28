import { useState, type FormEvent } from 'react';
import type { Vertebra } from '../api/types';
import { Dropdown } from './Dropdown';
import { Icon } from './Icons';
import { Modal } from './Modal';

interface BatchDialogProps {
  vertebra: Vertebra;
  repeatId?: string | null;
  defaultCount?: number;
  onClose: () => void;
  onSubmit: (count: number, allTemplates: boolean) => Promise<string | null>;
}

export function BatchDialog({
  vertebra,
  repeatId,
  defaultCount = 5,
  onClose,
  onSubmit,
}: BatchDialogProps) {
  const [count, setCount] = useState(String(defaultCount));
  const [scope, setScope] = useState<'vertebra' | 'all'>('vertebra');
  const [submitting, setSubmitting] = useState(false);
  const [error, setError] = useState<string | null>(null);

  const handleSubmit = async (event: FormEvent) => {
    event.preventDefault();
    if (submitting) return;
    const value = Number(count);
    if (!Number.isFinite(value) || Math.trunc(value) < 1 || Math.trunc(value) > 50) {
      setError('后续帧数需在 1–50 之间。');
      return;
    }
    setSubmitting(true);
    setError(null);
    const result = await onSubmit(Math.trunc(value), scope === 'all');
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
      width={390}
    >
      <form className="dialog-form" onSubmit={handleSubmit}>
        {repeatId ? (
          <div className="dialog-scope-banner">
            <Icon name="layers" size={14} />
            <span>盲标副本 {repeatId} · 仅在该副本内批量生成草稿，不影响原始标注</span>
          </div>
        ) : null}
        <p className="dialog-hint">
          从当前帧的下一帧开始，沿用当前测量（或上一帧同椎体结果）生成草稿，最多应用到 N 帧。
          已有该椎体标注或缺失的帧会跳过；若后续出现已确认锚点，将做线性插值。
          “全部已有模板”会一次生成所有已配置椎体的草稿，并可一次撤销。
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
            onChange={(value) => setScope(value as 'vertebra' | 'all')}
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
            onChange={(event) => setCount(event.target.value)}
          />
        </div>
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
          <button type="submit" className="btn btn-primary" disabled={submitting}>
            {submitting ? '生成中…' : '生成草稿'}
          </button>
        </div>
      </form>
    </Modal>
  );
}
