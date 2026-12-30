import {
  useCallback,
  useEffect,
  useLayoutEffect,
  useMemo,
  useRef,
  useState,
} from 'react';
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
type BatchAction = 'accept' | 'reject';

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
export const REVIEW_QUEUE_MAX_LIMIT = 2000;

export function reviewQueueReloadLimit(loadedCount: number): number {
  return Math.min(
    REVIEW_QUEUE_MAX_LIMIT,
    Math.max(PAGE_SIZE, loadedCount),
  );
}
const BATCH_BUSY_KEY = '__batch__';

const NON_TEXT_INPUT_TYPES = new Set([
  'checkbox',
  'radio',
  'button',
  'submit',
  'reset',
  'range',
  'color',
  'file',
  'hidden',
]);

function isEditableShortcutTarget(element: HTMLElement | null): boolean {
  if (!element) return false;
  if (element.isContentEditable) return true;
  if (element.closest('textarea, select, [contenteditable="true"]')) return true;
  const input = element.closest('input');
  if (input) {
    const type = (input.type || 'text').toLowerCase();
    if (!NON_TEXT_INPUT_TYPES.has(type)) return true;
  }
  const combobox = element.closest('[role="combobox"]');
  if (combobox?.getAttribute('aria-expanded') === 'true') return true;
  if (element.closest('.dropdown-menu, [role="listbox"]')) return true;
  return false;
}

const FILTER_OPTIONS = [
  { value: 'all', label: '全部' },
  { value: 'ai', label: 'AI 草稿' },
  { value: 'manual', label: '人工草稿' },
  { value: 'missing', label: '缺失' },
];

function itemKey(item: ReviewQueueItem): string {
  return `${item.subject ?? ''}\u0000${item.series}\u0000${item.frame}\u0000${item.vertebra}\u0000${item.record_type}`;
}

function mergeKnownSeries(
  previous: string[],
  items: ReviewQueueItem[],
): string[] {
  const next = [...previous];
  for (const item of items) {
    if (item.series && !next.includes(item.series)) next.push(item.series);
  }
  return next.length === previous.length ? previous : next;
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
  const [refreshing, setRefreshing] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [filter, setFilter] = useState<ReviewFilter>('all');
  const [subjectFilter, setSubjectFilter] = useState('');
  const [seriesFilter, setSeriesFilter] = useState('all');
  const [busyKey, setBusyKey] = useState<string | null>(null);
  const [rejectTarget, setRejectTarget] = useState<ReviewQueueItem | null>(null);
  const [batchRejectTargets, setBatchRejectTargets] = useState<
    ReviewQueueItem[] | null
  >(null);
  const [batchAction, setBatchAction] = useState<BatchAction | null>(null);
  const [batchProgress, setBatchProgress] = useState<{
    done: number;
    total: number;
  } | null>(null);
  const [knownSeries, setKnownSeries] = useState<string[]>([]);
  const [selectedKeys, setSelectedKeys] = useState<Set<string>>(
    () => new Set(),
  );
  const [activeIndex, setActiveIndex] = useState(0);
  const requestIdRef = useRef(0);
  const itemsRef = useRef<ReviewQueueItem[]>(items);
  itemsRef.current = items;
  const scrollRef = useRef<HTMLDivElement>(null);
  const tableRef = useRef<HTMLTableElement>(null);
  const selectAllRef = useRef<HTMLInputElement>(null);
  const pendingScrollRef = useRef<number | null>(null);

  const loadPage = useCallback(
    async (offset: number, append: boolean) => {
      const requestId = requestIdRef.current + 1;
      requestIdRef.current = requestId;
      if (append) setLoadingMore(true);
      else {
        setLoading(true);
        setItems([]);
        setData(null);
        if (scrollRef.current) scrollRef.current.scrollTop = 0;
      }
      setError(null);
      try {
        const result = await fetchReviewQueue({
          subject: repeatActive ? subject : subjectFilter || undefined,
          repeat: repeatActive ?? undefined,
          series: seriesFilter === 'all' ? undefined : seriesFilter,
          kind: filter,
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
        setKnownSeries((previous) =>
          mergeKnownSeries(previous, result.items ?? []),
        );
        setItems((previous) => {
          const incoming = result.items ?? [];
          if (!append) return incoming;
          const seen = new Set(previous.map(itemKey));
          return [
            ...previous,
            ...incoming.filter((item) => {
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
    [filter, repeatActive, seriesFilter, subject, subjectFilter],
  );

  const reloadPreserveView = useCallback(async () => {
    const requestId = requestIdRef.current + 1;
    requestIdRef.current = requestId;
    setRefreshing(true);
    setError(null);
    const previousScroll = scrollRef.current?.scrollTop ?? 0;
    try {
      const limit = reviewQueueReloadLimit(itemsRef.current.length);
      const result = await fetchReviewQueue({
        subject: repeatActive ? subject : subjectFilter || undefined,
        repeat: repeatActive ?? undefined,
        series: seriesFilter === 'all' ? undefined : seriesFilter,
        kind: filter,
        limit,
        offset: 0,
      });
      if (requestId !== requestIdRef.current) return;
      const nextItems = result.items ?? [];
      setData((previous) =>
        previous
          ? {
              ...result,
              total: result.total ?? previous.total,
              counts: result.counts ?? previous.counts,
            }
          : result,
      );
      setKnownSeries((previous) => mergeKnownSeries(previous, nextItems));
      pendingScrollRef.current = previousScroll;
      setItems(nextItems);
      setSelectedKeys((previous) => {
        if (previous.size === 0) return previous;
        const valid = new Set(nextItems.map(itemKey));
        const next = new Set<string>();
        let changed = false;
        for (const key of previous) {
          if (valid.has(key)) next.add(key);
          else changed = true;
        }
        return changed ? next : previous;
      });
      setError(null);
    } catch (err) {
      if (requestId !== requestIdRef.current) return;
      setError(safeErrorMessage(err));
    } finally {
      if (requestId === requestIdRef.current) setRefreshing(false);
    }
  }, [filter, repeatActive, seriesFilter, subject, subjectFilter]);

  useEffect(() => {
    void loadPage(0, false);
  }, [loadPage]);

  useEffect(() => {
    setSelectedKeys(new Set());
    setActiveIndex(0);
    if (scrollRef.current) scrollRef.current.scrollTop = 0;
  }, [filter, repeatActive, seriesFilter, subject, subjectFilter]);

  useEffect(() => {
    setActiveIndex((previous) => {
      if (items.length === 0) return -1;
      return Math.min(Math.max(previous, 0), items.length - 1);
    });
  }, [items]);

  useLayoutEffect(() => {
    if (pendingScrollRef.current === null) return;
    const value = pendingScrollRef.current;
    pendingScrollRef.current = null;
    const frame = window.requestAnimationFrame(() => {
      if (scrollRef.current) scrollRef.current.scrollTop = value;
    });
    return () => window.cancelAnimationFrame(frame);
  }, [items]);

  const total = data?.total ?? data?.count ?? items.length;
  const hasMore =
    data && typeof data.total === 'number'
      ? items.length < data.total
      : Boolean(data?.truncated);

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
  const selectedCount = selectedKeys.size;
  const allSelected =
    items.length > 0 && items.every((item) => selectedKeys.has(itemKey(item)));
  const someSelected = items.some((item) => selectedKeys.has(itemKey(item)));

  useEffect(() => {
    if (selectAllRef.current) {
      selectAllRef.current.indeterminate = someSelected && !allSelected;
    }
  }, [someSelected, allSelected]);

  useEffect(() => {
    const row = tableRef.current?.querySelector<HTMLElement>('tr.is-active');
    row?.scrollIntoView?.({ block: 'nearest' });
  }, [activeIndex, items]);

  const handleAction = async (item: ReviewQueueItem, action: BatchAction) => {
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
      onNotify(
        `${action === 'accept' ? '接受' : '拒绝'}失败：${message}`,
        'error',
      );
      setBusyKey(null);
      return;
    }
    onChanged(item);
    onNotify(
      action === 'accept'
        ? `已接受 ${item.vertebra} 草稿`
        : `已拒绝并删除 ${item.vertebra} 草稿`,
      'success',
    );
    try {
      await reloadPreserveView();
    } finally {
      setBusyKey(null);
    }
  };

  const handleJump = (item: ReviewQueueItem) => {
    onJump(item);
    onClose();
  };

  const executeBatch = async (
    action: BatchAction,
    targets: ReviewQueueItem[],
  ) => {
    if (busyKey !== null || targets.length === 0) return;
    setBusyKey(BATCH_BUSY_KEY);
    setBatchAction(action);
    setBatchProgress({ done: 0, total: targets.length });
    setError(null);
    const succeeded: ReviewQueueItem[] = [];
    const failed: Array<{ item: ReviewQueueItem; message: string }> = [];
    try {
      for (let index = 0; index < targets.length; index += 1) {
        const item = targets[index];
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
          succeeded.push(item);
        } catch (err) {
          failed.push({ item, message: safeErrorMessage(err) });
        }
        setBatchProgress({ done: index + 1, total: targets.length });
      }

      if (succeeded.length > 0) {
        const succeededKeys = new Set(succeeded.map(itemKey));
        setSelectedKeys((previous) => {
          const next = new Set(previous);
          for (const key of succeededKeys) next.delete(key);
          return next;
        });
        onChanged(succeeded[succeeded.length - 1]);
      }

      if (failed.length === 0) {
        onNotify(
          action === 'accept'
            ? `已接受 ${succeeded.length} 条草稿`
            : `已拒绝并删除 ${succeeded.length} 条草稿`,
          'success',
        );
      } else {
        const firstMessage = failed[0].message;
        if (succeeded.length > 0) {
          onNotify(
            `${
              action === 'accept' ? '已接受' : '已拒绝'
            } ${succeeded.length} 条草稿，失败 ${failed.length} 条：${firstMessage}`,
            'error',
          );
        } else {
          onNotify(
            `${
              action === 'accept' ? '接受' : '拒绝'
            }失败 ${failed.length} 条草稿：${firstMessage}`,
            'error',
          );
        }
      }

      if (succeeded.length > 0) {
        await reloadPreserveView();
      }
    } finally {
      setBusyKey(null);
      setBatchAction(null);
      setBatchProgress(null);
    }
  };

  const currentSelectedItems = () =>
    items.filter((item) => selectedKeys.has(itemKey(item)));

  const requestBatch = (action: BatchAction) => {
    if (busy) return;
    const targets = currentSelectedItems();
    if (targets.length === 0) return;
    if (action === 'reject') {
      setBatchRejectTargets(targets);
      return;
    }
    void executeBatch('accept', targets);
  };

  const toggleSelected = (key: string) => {
    if (busy) return;
    setSelectedKeys((previous) => {
      const next = new Set(previous);
      if (next.has(key)) next.delete(key);
      else next.add(key);
      return next;
    });
  };

  const toggleSelectAll = () => {
    if (busy || items.length === 0) return;
    setSelectedKeys((previous) => {
      if (items.every((item) => previous.has(itemKey(item)))) {
        return new Set();
      }
      return new Set(items.map(itemKey));
    });
  };

  const keyboardActionRef = useRef({
    handleJump,
    handleAction,
  });
  keyboardActionRef.current = { handleJump, handleAction };

  useEffect(() => {
    const onKeyDown = (event: KeyboardEvent) => {
      if (event.defaultPrevented) return;
      if (event.isComposing || event.keyCode === 229) return;
      if (event.ctrlKey || event.metaKey || event.altKey) return;
      if (rejectTarget || batchRejectTargets) return;
      if (document.querySelectorAll('.modal-panel').length > 1) return;
      const activeElement =
        document.activeElement instanceof HTMLElement
          ? document.activeElement
          : null;
      if (isEditableShortcutTarget(activeElement)) return;
      if (document.querySelector('.dropdown-menu')) return;

      const key = event.key;
      const lower = key.length === 1 ? key.toLowerCase() : key;
      const activeItem =
        activeIndex >= 0 && activeIndex < items.length
          ? items[activeIndex]
          : null;

      if (lower === 'j' || key === 'ArrowDown') {
        if (items.length === 0) return;
        event.preventDefault();
        setActiveIndex((previous) =>
          Math.min(items.length - 1, Math.max(0, previous) + 1),
        );
        return;
      }
      if (lower === 'k' || key === 'ArrowUp') {
        if (items.length === 0) return;
        event.preventDefault();
        setActiveIndex((previous) =>
          Math.max(0, Math.min(items.length - 1, previous) - 1),
        );
        return;
      }
      if (key === 'Enter') {
        if (!activeItem || busy) return;
        event.preventDefault();
        keyboardActionRef.current.handleJump(activeItem);
        return;
      }
      if (lower === 'a') {
        if (!activeItem || busy) return;
        event.preventDefault();
        void keyboardActionRef.current.handleAction(activeItem, 'accept');
        return;
      }
      if (lower === 'r' || key === 'Delete') {
        if (!activeItem || busy) return;
        event.preventDefault();
        setRejectTarget(activeItem);
      }
    };
    window.addEventListener('keydown', onKeyDown);
    return () => window.removeEventListener('keydown', onKeyDown);
  }, [activeIndex, batchRejectTargets, busy, items, rejectTarget]);

  const totalLabel = `共 ${total} 条 · 已载入 ${items.length} 条`;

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
        <div
          className="review-queue-toolbar"
          tabIndex={-1}
          data-autofocus=""
        >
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
          <div className="review-queue-filters">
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
            />
            <Dropdown
              value={seriesFilter}
              options={seriesOptions}
              onChange={setSeriesFilter}
              ariaLabel="按序列筛选待复核草稿"
              size="sm"
              className="review-series-filter"
              disabled={seriesOptions.length <= 1}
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
        </div>

        <div className="review-queue-meta">
          {error && !data ? (
            <span className="muted-inline review-queue-load-error">加载失败</span>
          ) : (
            <>
              <span className="muted-inline">{totalLabel}</span>
              <span className="muted-inline review-queue-selected">
                已选 {selectedCount} 条
              </span>
            </>
          )}
          {loading || refreshing ? (
            <span className="muted-inline review-queue-status" role="status">
              <span className="spinner spinner-sm" />{' '}
              {refreshing ? '刷新中…' : '载入中…'}
            </span>
          ) : null}
          <span
            className="review-queue-hints"
            title="快捷键：J/K 选择 · A 接受 · R 拒绝 · Enter 跳转"
          >
            J/K 选择 · A 接受 · R 拒绝 · Enter 跳转
          </span>
        </div>

        <div
          className="review-queue-batchbar"
          role="group"
          aria-label="批量操作"
          aria-busy={busyKey === BATCH_BUSY_KEY || undefined}
        >
          <button
            type="button"
            className="btn btn-xs"
            disabled={selectedCount === 0 || busy}
            onClick={() => requestBatch('accept')}
          >
            {busyKey === BATCH_BUSY_KEY && batchAction === 'accept' ? (
              <>
                <span className="spinner spinner-sm" /> 处理中…
              </>
            ) : (
              `接受所选 (${selectedCount})`
            )}
          </button>
          <button
            type="button"
            className="btn btn-xs btn-danger"
            disabled={selectedCount === 0 || busy}
            onClick={() => requestBatch('reject')}
          >
            {busyKey === BATCH_BUSY_KEY && batchAction === 'reject' ? (
              <>
                <span className="spinner spinner-sm" /> 处理中…
              </>
            ) : (
              `拒绝所选 (${selectedCount})`
            )}
          </button>
          {busyKey === BATCH_BUSY_KEY && batchProgress ? (
            <span className="muted-inline review-queue-batch-progress" role="status">
              处理中… {batchProgress.done}/{batchProgress.total}
            </span>
          ) : null}
        </div>

        {error ? (
          <div className="dialog-error review-queue-error" role="alert">
            <span>{error}</span>
            <button
              type="button"
              className="btn btn-xs"
              onClick={() => void loadPage(0, false)}
            >
              重试
            </button>
          </div>
        ) : null}

        {loading && items.length === 0 ? (
          <div className="review-queue-skeleton" role="status" aria-live="polite">
            <div className="review-queue-skeleton-label">
              <span className="spinner spinner-sm" /> 正在载入待复核草稿…
            </div>
            <div className="skeleton-row" aria-hidden="true" />
            <div className="skeleton-row" aria-hidden="true" />
            <div className="skeleton-row" aria-hidden="true" />
          </div>
        ) : error && items.length === 0 ? null : !data ? null : items.length === 0 ? (
          <div className="dialog-empty review-queue-empty">
            <Icon name="inbox" size={22} />
            <span>没有待复核草稿</span>
          </div>
        ) : (
          <div
            ref={scrollRef}
            className="data-table-wrap review-queue-wrap"
          >
            <table ref={tableRef} className="data-table review-table">
              <thead>
                <tr>
                  <th scope="col" className="review-check-cell">
                    <input
                      ref={selectAllRef}
                      type="checkbox"
                      className="review-check"
                      aria-label="全选已加载条目"
                      checked={allSelected}
                      aria-checked={someSelected && !allSelected ? 'mixed' : allSelected}
                      disabled={busy || items.length === 0}
                      onChange={toggleSelectAll}
                    />
                  </th>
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
                {items.map((item, index) => {
                  const key = itemKey(item);
                  const missing = item.record_type === 'missing';
                  const isActive = index === activeIndex;
                  const isChecked = selectedKeys.has(key);
                  return (
                    <tr
                      key={key}
                      className={`${isActive ? 'is-active' : ''} ${
                        isChecked ? 'is-selected' : ''
                      }`}
                      aria-selected={isActive}
                      data-active={isActive ? 'true' : undefined}
                      onClick={() => setActiveIndex(index)}
                    >
                      <td className="review-check-cell">
                        <input
                          type="checkbox"
                          className="review-check"
                          aria-label={`选择 ${item.frame} ${item.vertebra} ${item.record_type}`}
                          checked={isChecked}
                          disabled={busy}
                          onClick={(event) => event.stopPropagation()}
                          onChange={() => toggleSelected(key)}
                        />
                      </td>
                      <td
                        className="cell-muted"
                        title={item.subject ?? subject}
                      >
                        {item.subject ?? subject}
                      </td>
                      <td className="cell-muted" title={item.series}>
                        {item.series}
                      </td>
                      <td className="cell-mono" title={item.frame}>
                        {item.frame}
                      </td>
                      <td className="cell-strong">{item.vertebra}</td>
                      <td>
                        <span
                          className={`review-type ${
                            missing ? 'is-missing' : 'is-measurement'
                          }`}
                        >
                          {missing ? '缺失' : '标注'}
                        </span>
                      </td>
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
                            onClick={(event) => {
                              event.stopPropagation();
                              handleJump(item);
                            }}
                          >
                            跳转
                          </button>
                          <button
                            type="button"
                            className="btn btn-xs"
                            disabled={busy}
                            onClick={(event) => {
                              event.stopPropagation();
                              void handleAction(item, 'accept');
                            }}
                          >
                            接受
                          </button>
                          <button
                            type="button"
                            className="btn btn-xs"
                            disabled={busy}
                            onClick={(event) => {
                              event.stopPropagation();
                              setRejectTarget(item);
                            }}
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
              disabled={loadingMore || loading || busy}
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
          message={`将删除 ${rejectTarget.subject ?? subject} · ${rejectTarget.series} · ${rejectTarget.frame} 的 ${rejectTarget.vertebra} 待复核草稿；不影响已确认记录，可用撤销恢复。`}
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
      {batchRejectTargets ? (
        <ConfirmDialog
          title={`拒绝所选 ${batchRejectTargets.length} 条草稿？`}
          message={`将删除选中的 ${batchRejectTargets.length} 条待复核草稿；不影响已确认记录，可用撤销恢复。`}
          confirmLabel="拒绝并删除"
          danger
          onCancel={() => setBatchRejectTargets(null)}
          onConfirm={() => {
            const targets = batchRejectTargets;
            setBatchRejectTargets(null);
            if (targets) void executeBatch('reject', targets);
          }}
        />
      ) : null}
    </>
  );
}
