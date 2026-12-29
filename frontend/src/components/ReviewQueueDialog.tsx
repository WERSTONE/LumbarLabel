import { useCallback, useEffect, useMemo, useRef, useState } from 'react';
import {
  confirmMeasurements,
  deleteMeasurement,
  errorMessage,
  fetchReviewQueue,
} from '../api/client';
import type { ReviewQueueItem, ReviewQueueResponse } from '../api/types';
import { fmtSigned } from '../geometry';
import { MISSING_REASON_LABELS } from '../state';
import { Dropdown } from './Dropdown';
import { Icon } from './Icons';
import { Modal } from './Modal';

type ReviewFilter = 'all' | 'ai' | 'manual' | 'missing';
type NotifyTone = 'info' | 'success' | 'error';

interface ReviewQueueDialogProps {
  subject: string;
  repeatActive?: string | null;
  onClose: () => void;
  onJump: (item: ReviewQueueItem) => void;
  onChanged: (item: ReviewQueueItem) => void;
  onNotify: (message: string, tone: NotifyTone) => void;
}

const FILTER_OPTIONS = [
  { value: 'all', label: '全部' },
  { value: 'ai', label: 'AI 草稿' },
  { value: 'manual', label: '人工草稿' },
  { value: 'missing', label: '缺失' },
];

function itemKey(item: ReviewQueueItem): string {
  return `${item.series}\u0000${item.frame}\u0000${item.vertebra}\u0000${item.record_type}`;
}

function measurementMeta(item: ReviewQueueItem): string {
  const parts: string[] = [];
  if (typeof item.angle_deg === 'number' && Number.isFinite(item.angle_deg)) {
    parts.push(`${fmtSigned(item.angle_deg, 1)}°`);
  }
  if (typeof item.lam === 'number' && Number.isFinite(item.lam)) {
    parts.push(`×${item.lam.toFixed(2)}`);
  }
  return parts.length > 0 ? parts.join(' · ') : '—';
}

function missingLabel(item: ReviewQueueItem): string {
  if (!item.missing_reason) return '缺失';
  return MISSING_REASON_LABELS[item.missing_reason] ?? item.missing_reason;
}

export function ReviewQueueDialog({
  subject,
  repeatActive,
  onClose,
  onJump,
  onChanged,
  onNotify,
}: ReviewQueueDialogProps) {
  const [data, setData] = useState<ReviewQueueResponse | null>(null);
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState<string | null>(null);
  const [filter, setFilter] = useState<ReviewFilter>('all');
  const [busyKey, setBusyKey] = useState<string | null>(null);
  const requestIdRef = useRef(0);

  const loadQueue = useCallback(async () => {
    const requestId = requestIdRef.current + 1;
    requestIdRef.current = requestId;
    setLoading(true);
    setError(null);
    try {
      const result = await fetchReviewQueue(subject, 500);
      if (requestId !== requestIdRef.current) return;
      setData(result);
      setError(null);
    } catch (err) {
      if (requestId !== requestIdRef.current) return;
      setError(errorMessage(err));
    } finally {
      if (requestId === requestIdRef.current) setLoading(false);
    }
  }, [subject]);

  useEffect(() => {
    void loadQueue();
  }, [loadQueue]);

  const items = data?.items ?? [];
  const filtered = useMemo(() => {
    switch (filter) {
      case 'ai':
        return items.filter((item) => item.ai);
      case 'manual':
        return items.filter((item) => !item.ai);
      case 'missing':
        return items.filter((item) => item.record_type === 'missing');
      default:
        return items;
    }
  }, [items, filter]);

  const counts = data?.counts;
  const chips: Array<{ label: string; className: string }> = [];
  if (counts) {
    chips.push({ label: `全部 ${counts.all}`, className: 'chip-muted' });
    if (counts.ai_drafts > 0) {
      chips.push({ label: `AI 草稿 ${counts.ai_drafts}`, className: 'chip-ai' });
    }
    if (counts.manual_drafts > 0) {
      chips.push({ label: `人工草稿 ${counts.manual_drafts}`, className: 'chip-muted' });
    }
    if (counts.missing_drafts > 0) {
      chips.push({ label: `缺失 ${counts.missing_drafts}`, className: 'chip-yellow' });
    }
    if (counts.frames > 0) {
      chips.push({ label: `涉及帧 ${counts.frames}`, className: 'chip-muted' });
    }
  }

  const busy = busyKey !== null;

  const handleAction = async (item: ReviewQueueItem, action: 'accept' | 'reject') => {
    if (busy) return;
    setBusyKey(itemKey(item));
    setError(null);
    try {
      if (action === 'accept') {
        await confirmMeasurements({
          subject,
          series: item.series,
          frame: item.frame,
          vertebrae: [item.vertebra],
        });
      } else {
        await deleteMeasurement({
          subject,
          series: item.series,
          frame: item.frame,
          vertebra: item.vertebra,
        });
      }
    } catch (err) {
      setError(errorMessage(err));
      setBusyKey(null);
      return;
    }
    onChanged(item);
    onNotify(
      action === 'accept' ? `已接受 ${item.vertebra} 草稿` : `已拒绝 ${item.vertebra} 草稿`,
      'success',
    );
    try {
      await loadQueue();
    } finally {
      setBusyKey(null);
    }
  };

  const handleJump = (item: ReviewQueueItem) => {
    onJump(item);
    onClose();
  };

  return (
    <Modal
      title={`待复核队列 · ${subject}`}
      onClose={onClose}
      width={780}
      className="review-queue-modal"
    >
      <div className="review-queue-toolbar">
        <div className="review-queue-chips">
          {repeatActive ? (
            <span className="chip chip-repeat">
              盲标 {repeatActive} · 队列仅含原始主标注
            </span>
          ) : null}
          {chips.map((chip) => (
            <span key={chip.label} className={`chip ${chip.className}`}>
              {chip.label}
            </span>
          ))}
        </div>
        <span className="modal-actions-spacer" />
        {data?.truncated ? (
          <span className="muted-inline">仅显示前 {data.count} 条</span>
        ) : null}
        <Dropdown
          value={filter}
          options={FILTER_OPTIONS}
          onChange={(value) => setFilter(value as ReviewFilter)}
          ariaLabel="筛选待复核草稿"
          size="sm"
          className="review-filter"
          disabled={!data}
        />
      </div>

      {error ? (
        <div className="dialog-error review-queue-error" role="alert">
          <span>{error}</span>
          {!data ? (
            <button
              type="button"
              className="btn btn-xs"
              onClick={() => void loadQueue()}
            >
              重试
            </button>
          ) : null}
        </div>
      ) : null}

      {loading && !data ? (
        <div className="dialog-loading">
          <span className="spinner spinner-sm" /> 正在载入待复核草稿…
        </div>
      ) : !data ? null : data.items.length === 0 ? (
        <div className="dialog-empty">
          <Icon name="inbox" size={22} />
          <span>没有待复核草稿</span>
        </div>
      ) : filtered.length === 0 ? (
        <div className="dialog-empty">
          <Icon name="inbox" size={22} />
          <span>没有匹配的待复核草稿</span>
        </div>
      ) : (
        <div className="data-table-wrap review-queue-wrap">
          <table className="data-table review-table">
            <thead>
              <tr>
                <th scope="col">序列</th>
                <th scope="col">帧</th>
                <th scope="col">椎体</th>
                <th scope="col">类型</th>
                <th scope="col">角度/λ</th>
                <th scope="col">来源</th>
                <th scope="col" aria-label="操作" />
              </tr>
            </thead>
            <tbody>
              {filtered.map((item) => {
                const key = itemKey(item);
                const missing = item.record_type === 'missing';
                return (
                  <tr key={key}>
                    <td className="cell-muted">{item.series}</td>
                    <td className="cell-mono">{item.frame}</td>
                    <td className="cell-strong">{item.vertebra}</td>
                    <td>{missing ? '缺失' : '标注'}</td>
                    <td
                      className={missing ? 'cell-message' : undefined}
                      title={missing ? item.note || undefined : undefined}
                    >
                      {missing ? missingLabel(item) : measurementMeta(item)}
                    </td>
                    <td>
                      {item.ai ? (
                        <span className="ai-tag">AI</span>
                      ) : (
                        <span className="cell-muted">人工</span>
                      )}
                    </td>
                    <td className="cell-action">
                      <span className="review-row-actions">
                        <button
                          type="button"
                          className="btn btn-xs"
                          disabled={busy}
                          onClick={() => handleJump(item)}
                        >
                          跳转
                        </button>
                        <button
                          type="button"
                          className="btn btn-xs"
                          disabled={busy}
                          onClick={() => void handleAction(item, 'accept')}
                        >
                          接受
                        </button>
                        <button
                          type="button"
                          className="btn btn-xs"
                          disabled={busy}
                          onClick={() => void handleAction(item, 'reject')}
                        >
                          拒绝
                        </button>
                      </span>
                    </td>
                  </tr>
                );
              })}
            </tbody>
          </table>
        </div>
      )}
    </Modal>
  );
}
