import { useCallback, useEffect, useMemo, useState } from 'react';
import type {
  RepeatAggregateResponse,
  RepeatCompareResponse,
  RepeatCompareRow,
} from '../api/types';
import { safeErrorMessage } from '../api/client';
import { nextRepeatId, validateRepeatId } from '../state';
import { Dropdown } from './Dropdown';
import { Icon } from './Icons';
import { Modal } from './Modal';

interface RepeatsDialogProps {
  frameLabel: string;
  activeRepeat: string | null;
  repeatIds: string[];
  onClose: () => void;
  onSwitch: (repeat: string | null) => void;
  onStart: (repeatId: string) => Promise<string | null>;
  onRefresh: () => Promise<string[]>;
  onDelete: (repeatId: string) => Promise<string | null>;
  onOpenCompare: (repeatId: string) => void;
  onOpenAggregate: () => void;
}

export function RepeatsDialog({
  frameLabel,
  activeRepeat,
  repeatIds,
  onClose,
  onSwitch,
  onStart,
  onRefresh,
  onDelete,
  onOpenCompare,
  onOpenAggregate,
}: RepeatsDialogProps) {
  const [newId, setNewId] = useState(() => nextRepeatId([...repeatIds, ...(activeRepeat ? [activeRepeat] : [])]));
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [deleteTarget, setDeleteTarget] = useState(activeRepeat ?? '');
  const [confirmingDelete, setConfirmingDelete] = useState(false);
  const [deleting, setDeleting] = useState(false);
  const [deleteError, setDeleteError] = useState<string | null>(null);

  useEffect(() => {
    void onRefresh();
  }, [onRefresh]);

  const allIds = useMemo(() => {
    const ids = [...repeatIds];
    if (activeRepeat && !ids.includes(activeRepeat)) ids.push(activeRepeat);
    return ids;
  }, [activeRepeat, repeatIds]);

  const selectorOptions = [
    { value: '', label: '主标注' },
    ...allIds.map((id) => ({ value: id, label: id })),
  ];
  const compareTarget = activeRepeat ?? allIds[0] ?? null;

  useEffect(() => {
    if (deleteTarget && allIds.includes(deleteTarget)) return;
    setDeleteTarget(activeRepeat && allIds.includes(activeRepeat) ? activeRepeat : allIds[0] ?? '');
    setConfirmingDelete(false);
  }, [activeRepeat, allIds, deleteTarget]);

  const handleStart = async () => {
    if (busy) return;
    const validation = validateRepeatId(newId);
    if (validation) {
      setError(validation);
      return;
    }
    if (allIds.includes(newId.trim())) {
      setError(`盲标编号 ${newId.trim()} 已存在，请在“盲标副本”中直接选择切换`);
      return;
    }
    setBusy(true);
    setError(null);
    const result = await onStart(newId);
    setBusy(false);
    if (result) {
      setError(result);
      return;
    }
    onClose();
  };

  const handleDelete = async () => {
    if (deleting || !deleteTarget) return;
    setDeleting(true);
    setDeleteError(null);
    const result = await onDelete(deleteTarget);
    if (result) {
      setDeleteError(result);
      setDeleting(false);
      return;
    }
    await onRefresh();
    setDeleting(false);
    setConfirmingDelete(false);
  };

  return (
    <Modal
      title="盲标与重复性"
      onClose={onClose}
      width={430}
      className="repeat-modal"
      closeDisabled={busy || deleting}
    >
      <div className="repeat-dialog">
        <div className="repeat-scope-banner">
          <Icon name="layers" size={14} />
          <span>
            {activeRepeat
              ? `盲标副本 ${activeRepeat} · 与主标注隔离`
              : '当前编辑主标注'}
          </span>
        </div>
        <div className="dialog-hint repeat-frame">{frameLabel}</div>
        <div
          className="field"
          title="切换后写入仅作用于当前副本，不会改动主标注"
        >
          <label className="field-label" htmlFor="repeat-selector">
            盲标副本
          </label>
          <Dropdown
            id="repeat-selector"
            value={activeRepeat ?? ''}
            options={selectorOptions}
            onChange={(value) => {
              if (busy || deleting) return;
              onSwitch(value || null);
              onClose();
            }}
            ariaLabel="切换盲标副本"
            title="切换后写入仅作用于当前副本，不会改动主标注"
            disabled={busy || deleting}
            dataAutofocus
          />
        </div>

        <div className="repeat-start-row">
          <div className="field repeat-start-field">
            <label className="field-label" htmlFor="repeat-new-id">
              新建盲标编号
            </label>
            <input
              id="repeat-new-id"
              className="text-input"
              value={newId}
              maxLength={64}
              spellCheck={false}
              disabled={busy}
              onChange={(event) => setNewId(event.target.value)}
              onKeyDown={(event) => {
                if (event.key === 'Enter') {
                  event.preventDefault();
                  void handleStart();
                }
              }}
            />
          </div>
          <button
            type="button"
            className="btn btn-primary repeat-start-btn"
            disabled={busy || !newId.trim()}
            onClick={() => void handleStart()}
          >
            <Icon name="layers" size={14} />
            {busy ? '进入中…' : '新建并进入'}
          </button>
        </div>

        {error ? (
          <div className="dialog-error" role="alert">
            {error}
          </div>
        ) : null}

        {allIds.length > 0 ? (
          <div className="repeat-delete-zone">
            <div className="repeat-delete-head">
              <span className="field-label">删除盲标副本</span>
              <span
                className="muted-inline repeat-delete-hint"
                title="删除该副本在对象内所有帧的记录，删除后可撤销恢复"
              >
                删除该副本全部帧；删除后可撤销恢复
              </span>
            </div>
            <div className="repeat-delete-row">
              <Dropdown
                value={deleteTarget}
                options={allIds.map((id) => ({ value: id, label: id }))}
                onChange={(value) => {
                  setDeleteTarget(value);
                  setConfirmingDelete(false);
                  setDeleteError(null);
                }}
                ariaLabel="选择要删除的盲标副本"
                className="repeat-delete-select"
                disabled={busy || deleting}
              />
              {confirmingDelete ? (
                <>
                  <button
                    type="button"
                    className="btn btn-sm btn-danger"
                    disabled={deleting}
                    onClick={() => void handleDelete()}
                  >
                    {deleting ? '删除中…' : '确认删除'}
                  </button>
                  <button
                    type="button"
                    className="btn btn-sm"
                    disabled={deleting}
                    onClick={() => setConfirmingDelete(false)}
                  >
                    取消
                  </button>
                </>
              ) : (
                <button
                  type="button"
                  className="btn btn-sm btn-danger-ghost"
                  disabled={busy || deleting || !deleteTarget}
                  onClick={() => setConfirmingDelete(true)}
                >
                  <Icon name="trash" size={13} />
                  删除…
                </button>
              )}
            </div>
            {deleteError ? (
              <div className="dialog-error" role="alert">
                {deleteError}
              </div>
            ) : null}
          </div>
        ) : null}

        <div className="repeat-dialog-links">
          <button
            type="button"
            className="btn"
            disabled={!compareTarget || busy || deleting}
            title={compareTarget ? `对比主标注与 ${compareTarget}` : '还没有盲标副本可对比'}
            onClick={() => compareTarget && onOpenCompare(compareTarget)}
          >
            <Icon name="layers" size={14} />
            对比当前帧
          </button>
          <button
            type="button"
            className="btn"
            disabled={busy || deleting}
            onClick={onOpenAggregate}
          >
            <Icon name="chart" size={14} />
            汇总全部盲标
          </button>
        </div>
      </div>
    </Modal>
  );
}

function formatNum(value: number | null | undefined, digits = 2): string {
  if (value === null || value === undefined || !Number.isFinite(value)) return '—';
  return value.toFixed(digits);
}

interface RepeatCompareDialogProps {
  frameLabel: string;
  repeatIds: string[];
  initialRepeat: string;
  onClose: () => void;
  onLoad: (repeatId: string) => Promise<RepeatCompareResponse>;
}

function rowStatusLabel(row: RepeatCompareRow): string {
  if (row.status === 'both') return '已配对';
  if (row.status === 'missing_in_repeat') return '副本缺失';
  if (row.status === 'missing_in_primary') return '主标注缺失';
  return row.status;
}

export function RepeatCompareDialog({
  frameLabel,
  repeatIds,
  initialRepeat,
  onClose,
  onLoad,
}: RepeatCompareDialogProps) {
  const [repeat, setRepeat] = useState(initialRepeat);
  const [data, setData] = useState<RepeatCompareResponse | null>(null);
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState<string | null>(null);

  const ids = useMemo(() => {
    const merged = [...repeatIds];
    if (initialRepeat && !merged.includes(initialRepeat)) merged.push(initialRepeat);
    if (repeat && !merged.includes(repeat)) merged.push(repeat);
    return merged;
  }, [initialRepeat, repeat, repeatIds]);

  const load = useCallback(async (target: string) => {
    setLoading(true);
    setError(null);
    try {
      setData(await onLoad(target));
    } catch (err) {
      setError(safeErrorMessage(err));
      setData(null);
    } finally {
      setLoading(false);
    }
  }, [onLoad]);

  useEffect(() => {
    void load(repeat);
  }, [load, repeat]);

  const summary = data?.summary;
  const rows = data?.rows ?? [];

  return (
    <Modal title={`盲标对比 · ${frameLabel}`} onClose={onClose} width={760} className="compare-modal">
      <div className="compare-toolbar">
        <span className="field-label">对比副本</span>
        <Dropdown
          value={repeat}
          options={ids.map((id) => ({ value: id, label: id }))}
          onChange={setRepeat}
          ariaLabel="选择对比盲标副本"
          className="compare-repeat-select"
          disabled={loading}
          dataAutofocus
        />
        <span className="modal-actions-spacer" />
        <button type="button" className="btn btn-sm" disabled={loading} onClick={() => void load(repeat)}>
          <Icon name="refresh" size={13} /> 刷新
        </button>
      </div>
      {error ? (
        <div className="dialog-error" role="alert">
          {error}
        </div>
      ) : null}
      {loading ? (
        <div className="dialog-loading">
          <span className="spinner spinner-sm" /> 正在计算…
        </div>
      ) : error ? null : !data ? (
        <div className="dialog-empty">
          <Icon name="alert" size={20} />
          <span>暂无对比结果</span>
        </div>
      ) : (
        <>
          <div
            className="summary-grid"
            role="group"
            aria-label="统计仅含双方均测的配对椎体；缺失与方向不一致单列计数"
          >
            <div className="summary-cell">
              <span className="metric-label">配对椎体</span>
              <span className="summary-value">{summary?.n ?? 0}</span>
            </div>
            <div className="summary-cell">
              <span className="metric-label">质心距离（均值 / 最大）</span>
              <span className="summary-value">
                {formatNum(summary?.mean_distance_px, 1)} / {formatNum(summary?.max_distance_px, 1)} px
              </span>
            </div>
            <div className="summary-cell">
              <span className="metric-label">角度差（均值 / 最大）</span>
              <span className="summary-value">
                {formatNum(summary?.mean_angle_diff_deg, 1)}° / {formatNum(summary?.max_angle_diff_deg, 1)}°
              </span>
            </div>
            <div className="summary-cell">
              <span className="metric-label">面积比（均值）</span>
              <span className="summary-value">{formatNum(summary?.mean_area_ratio, 3)}</span>
            </div>
            <div className="summary-cell">
              <span className="metric-label">副本缺失 / 主标注缺失 / 方向不一致</span>
              <span className="summary-value">
                {summary?.missing_in_repeat ?? 0} / {summary?.missing_in_primary ?? 0} /{' '}
                {summary?.sign_mismatch ?? 0}
              </span>
            </div>
          </div>
          {rows.length === 0 ? (
            <div className="dialog-empty">
              <span>双方均无测量</span>
            </div>
          ) : (
            <div className="data-table-wrap compare-table-wrap">
              <table className="data-table repeat-compare-table">
                <thead>
                  <tr>
                    <th scope="col">椎体</th>
                    <th scope="col">状态</th>
                    <th scope="col">质心距离</th>
                    <th scope="col">角度差</th>
                    <th scope="col">面积比</th>
                    <th scope="col">主标注 θ</th>
                    <th scope="col">副本 θ</th>
                    <th scope="col">方向</th>
                  </tr>
                </thead>
                <tbody>
                  {rows.map((row) => (
                    <tr key={row.vertebra}>
                      <td className="cell-strong">{row.vertebra}</td>
                      <td className={row.status === 'both' ? 'cell-ok' : 'cell-warn'}>
                        {rowStatusLabel(row)}
                      </td>
                      <td className="num-right">
                        {row.distance_px != null ? `${row.distance_px.toFixed(1)} px` : '—'}
                      </td>
                      <td className="num-right">
                        {row.angle_diff_deg != null ? `${row.angle_diff_deg.toFixed(1)}°` : '—'}
                      </td>
                      <td className="num-right">
                        {row.area_ratio != null ? row.area_ratio.toFixed(3) : '—'}
                      </td>
                      <td className="num-right">
                        {row.primary_angle != null ? `${row.primary_angle.toFixed(1)}°` : '—'}
                      </td>
                      <td className="num-right">
                        {row.repeat_angle != null ? `${row.repeat_angle.toFixed(1)}°` : '—'}
                      </td>
                      <td>
                        {row.status === 'both'
                          ? row.sign_mismatch
                            ? '不一致'
                            : '一致'
                          : '—'}
                      </td>
                    </tr>
                  ))}
                </tbody>
              </table>
            </div>
          )}
        </>
      )}
    </Modal>
  );
}

interface RepeatAggregateDialogProps {
  subject: string;
  onClose: () => void;
  onLoad: () => Promise<RepeatAggregateResponse>;
}

export function RepeatAggregateDialog({
  subject,
  onClose,
  onLoad,
}: RepeatAggregateDialogProps) {
  const [data, setData] = useState<RepeatAggregateResponse | null>(null);
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState<string | null>(null);

  const load = useCallback(async () => {
    setLoading(true);
    setError(null);
    try {
      setData(await onLoad());
    } catch (err) {
      setError(safeErrorMessage(err));
      setData(null);
    } finally {
      setLoading(false);
    }
  }, [onLoad]);

  useEffect(() => {
    void load();
  }, [load]);

  const summary = data?.summary;
  const byVertebra = data?.by_vertebra ?? {};

  const statsText = (
    stats: { n?: number; mean?: number | null; std?: number | null; max?: number | null } | undefined,
    digits: number,
    unit = '',
  ): string => {
    if (!stats || !stats.n) return '—';
    const mean = formatNum(stats.mean, digits);
    const std = formatNum(stats.std, digits);
    const max = formatNum(stats.max, digits);
    return `${mean} ± ${std}${unit}（max ${max}${unit}）`;
  };

  return (
    <Modal title={`盲标汇总 · ${subject}`} onClose={onClose} width={760} className="compare-modal">
      <div className="compare-toolbar">
        <span className="muted-inline">
          {loading ? '正在汇总…' : `共 ${summary?.frames ?? 0} 帧 · ${summary?.repeats ?? 0} 个盲标副本`}
        </span>
        <span className="modal-actions-spacer" />
        <button
          type="button"
          className="btn btn-sm"
          disabled={loading}
          data-autofocus
          onClick={() => void load()}
        >
          <Icon name="refresh" size={13} /> 刷新
        </button>
      </div>
      {error ? (
        <div className="dialog-error" role="alert">
          {error}
        </div>
      ) : null}
      {loading ? (
        <div className="dialog-loading">
          <span className="spinner spinner-sm" /> 正在汇总…
        </div>
      ) : error ? null : !data ? (
        <div className="dialog-empty">
          <Icon name="alert" size={20} />
          <span>暂无汇总结果</span>
        </div>
      ) : (
        <>
          <div
            className="summary-grid"
            role="group"
            aria-label="统计仅含双方均测的配对椎体；副本缺失、主标注缺失与方向不一致单列计数"
          >
            <div className="summary-cell">
              <span className="metric-label">配对数量</span>
              <span className="summary-value">{summary?.pairs ?? 0}</span>
            </div>
            <div className="summary-cell">
              <span className="metric-label">质心距离（均值 ± SD）</span>
              <span className="summary-value">{statsText(summary?.distance, 2, ' px')}</span>
            </div>
            <div className="summary-cell">
              <span className="metric-label">角度差（均值 ± SD）</span>
              <span className="summary-value">{statsText(summary?.angle, 2, '°')}</span>
            </div>
            <div className="summary-cell">
              <span className="metric-label">面积比（均值 ± SD）</span>
              <span className="summary-value">
                {summary?.area_ratio?.n
                  ? `${formatNum(summary.area_ratio.mean, 3)} ± ${formatNum(summary.area_ratio.std, 3)}（max ${formatNum(summary.area_ratio.max, 3)}）`
                  : '—'}
              </span>
            </div>
            <div className="summary-cell">
              <span className="metric-label">副本缺失 / 主标注缺失 / 方向不一致</span>
              <span className="summary-value">
                {summary?.missing_in_repeat ?? 0} / {summary?.missing_in_primary ?? 0} /{' '}
                {summary?.sign_mismatch ?? 0}
              </span>
            </div>
          </div>
          {Object.keys(byVertebra).length === 0 ? (
            <div className="dialog-empty">
              <span>暂无椎体统计</span>
            </div>
          ) : (
            <div className="data-table-wrap compare-table-wrap">
              <table className="data-table repeat-aggregate-table">
                <thead>
                  <tr>
                    <th scope="col">椎体</th>
                    <th scope="col">配对数</th>
                    <th scope="col">质心距离 (px)</th>
                    <th scope="col">角度差 (°)</th>
                    <th scope="col">面积比</th>
                    <th scope="col">方向不一致</th>
                  </tr>
                </thead>
                <tbody>
                  {Object.entries(byVertebra).map(([vertebra, stats]) => (
                    <tr key={vertebra}>
                      <td className="cell-strong">{vertebra}</td>
                      <td className="num-right">{stats.pairs ?? 0}</td>
                      <td className="num-right">{statsText(stats.distance, 2)}</td>
                      <td className="num-right">{statsText(stats.angle, 2)}</td>
                      <td className="num-right">{statsText(stats.area_ratio, 3)}</td>
                      <td className="num-right">{stats.sign_mismatch ?? 0}</td>
                    </tr>
                  ))}
                </tbody>
              </table>
            </div>
          )}
        </>
      )}
    </Modal>
  );
}
