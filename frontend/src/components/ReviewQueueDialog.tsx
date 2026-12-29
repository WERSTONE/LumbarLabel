import { useCallback, useEffect, useMemo, useRef, useState } from 'react';
import {
  confirmMeasurements,
  deleteMeasurement,
  fetchReviewQueue,
  safeErrorMessage,
} from '../api/client';
import type {
  ReviewQueueItem,
  ReviewQueueResponse,
  SeriesInfo,
} from '../api/types';
import { fmtSigned } from '../geometry';
import { MISSING_REASON_LABELS } from '../state';
import { ConfirmDialog } from './ConfirmDialog';
import { Dropdown } from './Dropdown';
import { Icon } from './Icons';
import { Modal } from './Modal';

type ReviewFilter = 'all' | 'ai' | 'manual' | 'missing';
type NotifyTone = 'info' | 'success' | 'error';

interface ReviewQueueDialogProps {
  subject: string;
  subjects?: string[];
  seriesList?: SeriesInfo[];
  repeatActive?: string | null;
  onClose: () => void;
  onJump: (item: ReviewQueueItem) => void;
  onChanged: (item: ReviewQueueItem) => void;
  onNotify: (message: string, tone: NotifyTone) => void;
}

const PAGE_SIZE = 100;

const FILTER_OPTIONS = [
  { value: 'all', label: '全部' },
  { value: 'ai', label: 'AI 草稿' },
  { value: 'manual', label: '人工草稿' },
  { value: 'missing', label: '缺失' },
];

function itemKey(item: ReviewQueueItem): string {
  return `${item.subject ?? ''}\u0000${item.series}\u0000${item.frame}\u0000${item.vertebra}\u0000${item.record_type}`;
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
  subjects = [],
  seriesList = [],
  repeatActive,
  onClose,
  onJump,
  onChanged,
  onNotify,
}: ReviewQueueDialogProps) {
  const [data, setData] = useState<ReviewQueueResponse | null>(null);
  const [items, setItems] = useState<ReviewQueueItem[]>([]);
  const [loading, setLoading] = useState(true);
  const [loadingMore, setLoadingMore] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [filter, setFilter] = useState<ReviewFilter>('all');
  const [subjectFilter, setSubjectFilter] = useState('');
  const [seriesFilter, setSeriesFilter] = useState('all');
  const [busyKey, setBusyKey] = useState<string | null>(null);
  const [rejectTarget, setRejectTarget] = useState<ReviewQueueItem | null>(null);
  const [knownSeries, setKnownSeries] = useState<string[]>([]);
  const requestIdRef = useRef(0);

  const loadPage = useCallback(
    async (offset: number, append: boolean) => {
      const requestId = requestIdRef.current + 1;
      requestIdRef.current = requestId;
      if (append) setLoadingMore(true);
      else {
        setLoading(true);
        setItems([]);
      }
      setError(null);
      try {
        const result = await fetchReviewQueue({
          subject: repeatActive ? subject : subjectFilter || undefined,
          repeat: repeatActive ?? undefined,
          series: seriesFilter === 'all' ? undefined : seriesFilter,
          limit: PAGE_SIZE,
          offset,
        });
        if (requestId !== requestIdRef.current) return;
        setData((previous) =>
          append && previous
            ? {
                ...result,
                total: result.total ?? previous.total,
                counts: result.counts ?? previous.counts,
              }
            : result,
        );
        setKnownSeries((previous) => {
          const next = [...previous];
          for (const item of result.items) {
            if (!next.includes(item.series)) next.push(item.series);
          }
          return next.length === previous.length ? previous : next;
        });
        setItems((previous) => {
          if (!append) return result.items;
          const seen = new Set(previous.map(itemKey));
          return [
            ...previous,
            ...result.items.filter((item) => {
              const key = itemKey(item);
              if (seen.has(key)) return false;
              seen.add(key);
              return true;
            }),
          ];
        });
        setError(null);
      } catch (err) {
        if (requestId !== requestIdRef.current) return;
        setError(safeErrorMessage(err));
      } finally {
        if (requestId === requestIdRef.current) {
          setLoading(false);
          setLoadingMore(false);
        }
      }
    },
    [repeatActive, seriesFilter, subject, subjectFilter],
  );

  useEffect(() => {
    void loadPage(0, false);
  }, [loadPage]);

  const total = data?.total ?? data?.count ?? items.length;
  const hasMore =
    data && typeof data.total === 'number'
      ? items.length < data.total
      : Boolean(data?.truncated);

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

  const subjectOptions = useMemo(() => {
    if (repeatActive) return [{ value: subject, label: subject }];
    const names = [...subjects];
    if (subject && !names.includes(subject)) names.unshift(subject);
    return [
      { value: '', label: '全部对象' },
      ...names.map((name) => ({ value: name, label: name })),
    ];
  }, [repeatActive, subject, subjects]);

  const seriesOptions = useMemo(() => {
    const names: string[] = [];
    const add = (name: string | undefined | null) => {
      if (name && !names.includes(name)) names.push(name);
    };
    for (const name of knownSeries) add(name);
    for (const item of items) add(item.series);
    if (!subjectFilter || subjectFilter === subject) {
      for (const entry of seriesList) add(entry.name);
    }
    add(seriesFilter === 'all' ? undefined : seriesFilter);
    return [
      { value: 'all', label: '全部序列' },
      ...names.map((name) => ({ value: name, label: name })),
    ];
  }, [items, knownSeries, seriesFilter, seriesList, subject, subjectFilter]);

  const counts = data?.counts;
  const chips: Array<{
    label: string;
    className: string;
    filter?: ReviewFilter;
  }> = [];
  if (counts) {
    chips.push({ label: `全部 ${counts.all}`, className: 'chip-muted', filter: 'all' });
    if (counts.ai_drafts > 0) {
      chips.push({
        label: `AI 草稿 ${counts.ai_drafts}`,
        className: 'chip-ai',
        filter: 'ai',
      });
    }
    if (counts.manual_drafts > 0) {
      chips.push({
        label: `人工草稿 ${counts.manual_drafts}`,
        className: 'chip-muted',
        filter: 'manual',
      });
    }
    if (counts.missing_drafts > 0) {
      chips.push({
        label: `缺失 ${counts.missing_drafts}`,
        className: 'chip-yellow',
        filter: 'missing',
      });
    }
  }

  const busy = busyKey !== null;

  const handleAction = async (item: ReviewQueueItem, action: 'accept' | 'reject') => {
    if (busy) return;
    setBusyKey(itemKey(item));
    setError(null);
    const itemSubject = item.subject ?? subject;
    try {
      if (action === 'accept') {
        await confirmMeasurements({
          subject: itemSubject,
          series: item.series,
          frame: item.frame,
          vertebrae: [item.vertebra],
          repeat: repeatActive ?? undefined,
        });
      } else {
        await deleteMeasurement({
          subject: itemSubject,
          series: item.series,
          frame: item.frame,
          vertebra: item.vertebra,
          repeat: repeatActive ?? undefined,
        });
      }
    } catch (err) {
      const message = safeErrorMessage(err);
      setError(message);
      onNotify(`${action === 'accept' ? '接受' : '拒绝'}失败：${message}`, 'error');
      setBusyKey(null);
      return;
    }
    onChanged(item);
    onNotify(
      action === 'accept' ? `已接受 ${item.vertebra} 草稿` : `已拒绝并删除 ${item.vertebra} 草稿`,
      'success',
    );
    try {
      await loadPage(0, false);
    } finally {
      setBusyKey(null);
    }
  };

  const handleJump = (item: ReviewQueueItem) => {
    onJump(item);
    onClose();
  };

  const totalLabel =
    filtered.length === items.length
      ? `共 ${total} 条 · 已载入 ${items.length} 条`
      : `显示 ${filtered.length} / 已载入 ${items.length} · 共 ${total} 条`;

  const queueTitle = repeatActive
    ? `待复核队列 · 盲标 ${repeatActive}`
    : subjectFilter
      ? `待复核队列 · ${subjectFilter}`
      : '待复核队列 · 全部对象';

  return (
    <>
      <Modal
        title={queueTitle}
        onClose={onClose}
        width={860}
        className="review-queue-modal"
      >
        <div className="review-queue-toolbar">
          <div className="review-queue-chips">
            {repeatActive ? (
              <span className="chip chip-repeat">
                盲标 {repeatActive} · 仅显示该副本草稿
              </span>
            ) : null}
            {chips.map((chip) => (
              <button
                key={chip.label}
                type="button"
                className={`chip chip-button ${chip.className} ${
                  chip.filter === filter ? 'is-active' : ''
                }`}
                aria-pressed={chip.filter === filter}
                onClick={() => chip.filter && setFilter(chip.filter)}
              >
                {chip.label}
              </button>
            ))}
            {counts && counts.frames > 0 ? (
              <span className="chip chip-muted chip-stat">涉及帧 {counts.frames}</span>
            ) : null}
          </div>
          <span className="modal-actions-spacer" />
          <Dropdown
            value={repeatActive ? subject : subjectFilter}
            options={subjectOptions}
            onChange={(value) => {
              setSubjectFilter(value);
              setSeriesFilter('all');
            }}
            ariaLabel="按对象筛选待复核草稿"
            size="sm"
            className="review-subject-filter"
            disabled={Boolean(repeatActive) || subjectOptions.length <= 1}
            dataAutofocus={!repeatActive}
          />
          <Dropdown
            value={seriesFilter}
            options={seriesOptions}
            onChange={setSeriesFilter}
            ariaLabel="按序列筛选待复核草稿"
            size="sm"
            className="review-series-filter"
            disabled={seriesOptions.length <= 1}
            dataAutofocus={Boolean(repeatActive)}
          />
          <Dropdown
            value={filter}
            options={FILTER_OPTIONS}
            onChange={(value) => setFilter(value as ReviewFilter)}
            ariaLabel="筛选待复核草稿类型"
            size="sm"
            className="review-filter"
            disabled={!data}
          />
        </div>

        <div className="review-queue-meta">
          <span className="muted-inline">{totalLabel}</span>
          {loading ? (
            <span className="muted-inline">
              <span className="spinner spinner-sm" /> 刷新中…
            </span>
          ) : null}
        </div>

        {error ? (
          <div className="dialog-error review-queue-error" role="alert">
            <span>{error}</span>
            {!data ? (
              <button
                type="button"
                className="btn btn-xs"
                onClick={() => void loadPage(0, false)}
              >
                重试
              </button>
            ) : null}
          </div>
        ) : null}

        {loading && items.length === 0 ? (
          <div className="dialog-loading">
            <span className="spinner spinner-sm" /> 正在载入待复核草稿…
          </div>
        ) : !data ? null : items.length === 0 ? (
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
                  <th scope="col">对象</th>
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
                      <td className="cell-muted">{item.subject ?? subject}</td>
                      <td className="cell-muted">{item.series}</td>
                      <td className="cell-mono">{item.frame}</td>
                      <td className="cell-strong">{item.vertebra}</td>
                      <td>{missing ? '缺失' : '标注'}</td>
                      <td className={missing ? 'cell-message' : undefined}>
                        {missing ? (
                          <div className="queue-cell-stack">
                            <span>{missingLabel(item)}</span>
                            {item.note ? (
                              <span
                                className="queue-note"
                                tabIndex={0}
                                title={item.note}
                              >
                                备注：{item.note}
                              </span>
                            ) : null}
                          </div>
                        ) : (
                          measurementMeta(item)
                        )}
                      </td>
                      <td>
                        {item.ai ? (
                          <span className="ai-tag">AI 草稿</span>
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
                            onClick={() => setRejectTarget(item)}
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

        {data && hasMore ? (
          <div className="review-queue-more">
            <button
              type="button"
              className="btn btn-sm"
              disabled={loadingMore || loading}
              onClick={() => void loadPage(items.length, true)}
            >
              {loadingMore ? (
                <>
                  <span className="spinner spinner-sm" /> 载入中…
                </>
              ) : (
                `加载更多（剩余 ${Math.max(0, total - items.length)} 条）`
              )}
            </button>
          </div>
        ) : null}
      </Modal>
      {rejectTarget ? (
        <ConfirmDialog
          title={`拒绝 ${rejectTarget.vertebra} 草稿？`}
          message={`将删除 ${rejectTarget.subject ?? subject} · ${rejectTarget.series} · ${rejectTarget.frame} 的 ${rejectTarget.vertebra} 待复核草稿；不会影响已确认记录，可用撤销恢复。`}
          confirmLabel="拒绝并删除"
          danger
          onCancel={() => setRejectTarget(null)}
          onConfirm={() => {
            const target = rejectTarget;
            setRejectTarget(null);
            void handleAction(target, 'reject');
          }}
        />
      ) : null}
    </>
  );
}
