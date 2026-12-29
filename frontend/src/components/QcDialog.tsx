import { useCallback, useEffect, useMemo, useRef, useState } from 'react';
import type { QCIssue, QCResponse, SeriesInfo } from '../api/types';
import { safeErrorMessage } from '../api/client';
import {
  formatQcMessage,
  formatQcReference,
  formatQcValue,
  QC_KIND_LABELS,
  qcKindLabel,
  qcValueColumnLabel,
} from '../state';
import { Dropdown } from './Dropdown';
import { Icon } from './Icons';
import { Modal } from './Modal';

interface QcDialogProps {
  subject: string;
  series?: string | null;
  seriesList?: SeriesInfo[];
  repeatActive?: string | null;
  onClose: () => void;
  loadIssues: (params?: { series?: string; limit?: number }) => Promise<QCResponse>;
  onJump: (issue: QCIssue) => void;
}

export function QcDialog({
  subject,
  series = null,
  seriesList = [],
  repeatActive,
  onClose,
  loadIssues,
  onJump,
}: QcDialogProps) {
  const [response, setResponse] = useState<QCResponse | null>(null);
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState<string | null>(null);
  const [seriesFilter, setSeriesFilter] = useState('all');
  const [kindFilter, setKindFilter] = useState('all');
  const requestIdRef = useRef(0);

  const load = useCallback(
    async (nextSeries = seriesFilter) => {
      const requestId = requestIdRef.current + 1;
      requestIdRef.current = requestId;
      setLoading(true);
      setError(null);
      try {
        const result = await loadIssues({
          series: nextSeries === 'all' ? undefined : nextSeries,
        });
        if (requestId !== requestIdRef.current) return;
        setResponse(result);
        setKindFilter((current) => {
          if (current === 'all') return current;
          const kinds = new Set((result.issues ?? []).map((issue) => issue.kind));
          return kinds.has(current) ? current : 'all';
        });
        const knownSeries = new Set<string>();
        for (const entry of seriesList) knownSeries.add(entry.name);
        for (const issue of result.issues ?? []) knownSeries.add(issue.series);
        if (nextSeries !== 'all' && knownSeries.size > 0 && !knownSeries.has(nextSeries)) {
          setSeriesFilter('all');
        }
      } catch (err) {
        if (requestId !== requestIdRef.current) return;
        setResponse(null);
        setError(safeErrorMessage(err));
      } finally {
        if (requestId === requestIdRef.current) setLoading(false);
      }
    },
    [loadIssues, seriesFilter, seriesList],
  );

  useEffect(() => {
    void load(seriesFilter);
    // Initial load and explicit filter changes are triggered via handlers;
    // seriesList identity should not force a rescan.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [loadIssues]);

  const issues = response?.issues ?? [];

  const seriesOptions = useMemo(() => {
    const names: string[] = [];
    const add = (name: string | undefined | null) => {
      if (name && !names.includes(name)) names.push(name);
    };
    for (const entry of seriesList) add(entry.name);
    if (series) add(series);
    for (const issue of issues) add(issue.series);
    if (seriesFilter !== 'all') add(seriesFilter);
    return [
      { value: 'all', label: '全部序列' },
      ...names.map((name) => ({ value: name, label: name })),
    ];
  }, [issues, series, seriesFilter, seriesList]);

  const kindOptions = useMemo(() => {
    const unique: string[] = [];
    for (const issue of issues) {
      if (!unique.includes(issue.kind)) unique.push(issue.kind);
    }
    if (kindFilter !== 'all' && !unique.includes(kindFilter)) unique.push(kindFilter);
    return [
      { value: 'all', label: '全部类型' },
      ...unique.map((kind) => ({
        value: kind,
        label: QC_KIND_LABELS[kind] ?? kind,
      })),
    ];
  }, [issues, kindFilter]);

  const filtered = useMemo(
    () =>
      issues.filter((issue) => kindFilter === 'all' || issue.kind === kindFilter),
    [issues, kindFilter],
  );
  const total = response?.total ?? response?.count ?? issues.length;
  const truncated = Boolean(response?.truncated);
  const countText = loading
    ? '正在扫描可疑帧…'
    : error
      ? '扫描失败'
      : `共 ${total} 条可疑记录${filtered.length !== issues.length ? ` · 当前筛选 ${filtered.length} 条` : ''}`;
  const valueHeader = qcValueColumnLabel(filtered);

  const handleSeriesChange = (next: string) => {
    setSeriesFilter(next);
    void load(next);
  };

  return (
    <Modal title={`可疑帧检查 · ${subject}`} onClose={onClose} width={840} className="qc-modal">
      <div className="qc-toolbar">
        {repeatActive ? (
          <span className="chip chip-repeat">
            盲标 {repeatActive} · 仅检查该副本标注
          </span>
        ) : null}
        <span className="muted-inline">{countText}</span>
        <span className="modal-actions-spacer" />
        <Dropdown
          value={seriesFilter}
          options={seriesOptions}
          onChange={handleSeriesChange}
          ariaLabel="按序列筛选可疑记录"
          size="sm"
          className="qc-filter"
          disabled={seriesOptions.length <= 1}
          dataAutofocus
        />
        <Dropdown
          value={kindFilter}
          options={kindOptions}
          onChange={setKindFilter}
          ariaLabel="按类型筛选可疑记录"
          size="sm"
          className="qc-filter"
          disabled={loading || issues.length === 0}
        />
        <button
          type="button"
          className="btn btn-sm"
          disabled={loading}
          onClick={() => void load()}
        >
          <Icon name="refresh" size={13} /> 重新扫描
        </button>
      </div>
      {truncated ? (
        <div className="dialog-warning qc-truncated" role="status">
          结果已截断：已载入 {issues.length} / 共 {total} 条；请按序列筛选缩小范围后重扫。
        </div>
      ) : null}
      {error ? (
        <div className="dialog-error" role="alert">
          <span>{error}</span>
          <button type="button" className="btn btn-xs" onClick={() => void load() }>
            重试
          </button>
        </div>
      ) : null}
      {loading ? (
        <div className="dialog-loading">
          <span className="spinner spinner-sm" /> 正在扫描可疑帧…
        </div>
      ) : error ? null : issues.length === 0 ? (
        <div className="dialog-empty">
          <Icon name="qc" size={22} />
          <span>未发现可疑帧。</span>
        </div>
      ) : filtered.length === 0 ? (
        <div className="dialog-empty">
          <Icon name="qc" size={22} />
          <span>没有匹配的可疑记录</span>
        </div>
      ) : (
        <div className="data-table-wrap qc-table-wrap">
          <table className="data-table qc-table">
            <thead>
              <tr>
                <th scope="col">序列</th>
                <th scope="col">帧</th>
                <th scope="col">椎体</th>
                <th scope="col">类型</th>
                <th scope="col">{valueHeader}</th>
                <th scope="col">参考</th>
                <th scope="col">说明</th>
                <th scope="col" aria-label="操作" />
              </tr>
            </thead>
            <tbody>
              {filtered.map((issue, index) => (
                <tr
                  key={`${issue.series}-${issue.frame}-${issue.vertebra}-${issue.kind}-${index}`}
                  title="双击跳转到该帧"
                  onDoubleClick={() => {
                    onJump(issue);
                    onClose();
                  }}
                >
                  <td className="cell-muted">{issue.series}</td>
                  <td className="cell-mono">{issue.frame}</td>
                  <td className="cell-strong">{issue.vertebra}</td>
                  <td>{qcKindLabel(issue.kind)}</td>
                  <td className="num-right">{formatQcValue(issue)}</td>
                  <td className="cell-muted">{formatQcReference(issue.reference)}</td>
                  <td className="cell-message">{formatQcMessage(issue)}</td>
                  <td className="cell-action">
                    <button
                      type="button"
                      className="btn btn-xs"
                      onClick={() => {
                        onJump(issue);
                        onClose();
                      }}
                    >
                      跳转
                    </button>
                  </td>
                </tr>
              ))}
            </tbody>
          </table>
        </div>
      )}
    </Modal>
  );
}
