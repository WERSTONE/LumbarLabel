import { useCallback, useEffect, useId, useMemo, useRef, useState } from 'react';
import type {
  QCIssue,
  QCResponse,
  QCSettingsResponse,
  QCThresholds,
  SeriesInfo,
} from '../api/types';
import {
  clearIgnoredQcIssues,
  fetchQcSettings,
  ignoreQcIssue,
  safeErrorMessage,
  updateQcSettings,
} from '../api/client';
import {
  formatQcMessage,
  formatQcReference,
  formatQcValue,
  QC_KIND_LABELS,
  qcKindLabel,
  qcValueColumnLabel,
} from '../state';
import { formatHistoryTime } from '../lib/history';
import { ConfirmDialog } from './ConfirmDialog';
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
  onOpenCurves?: () => void;
}

type ThresholdDraft = Record<keyof QCThresholds, string>;

interface ThresholdField {
  key: keyof QCThresholds;
  label: string;
  unit?: string;
  min: number;
  max: number;
  step: number;
  message: string;
}

const THRESHOLD_FIELDS: ThresholdField[] = [
  {
    key: 'angle_threshold',
    label: '角度阈值',
    unit: '°',
    min: 1,
    max: 120,
    step: 1,
    message: '角度阈值需在 1–120° 之间',
  },
  {
    key: 'shift_ratio',
    label: '质心位移比例',
    min: 0.05,
    max: 2,
    step: 0.01,
    message: '质心位移比例需在 0.05–2 之间',
  },
  {
    key: 'lam_ratio',
    label: 'λ 变化比例',
    min: 0.02,
    max: 2,
    step: 0.01,
    message: 'λ 变化比例需在 0.02–2 之间',
  },
  {
    key: 'edge_threshold',
    label: '边缘贴合阈值',
    min: 0,
    max: 1,
    step: 0.01,
    message: '边缘贴合阈值需在 0–1 之间',
  },
];

const EMPTY_DRAFT: ThresholdDraft = {
  angle_threshold: '',
  shift_ratio: '',
  lam_ratio: '',
  edge_threshold: '',
};

function draftsFromSettings(settings: QCSettingsResponse): ThresholdDraft {
  return {
    angle_threshold: String(settings.thresholds.angle_threshold),
    shift_ratio: String(settings.thresholds.shift_ratio),
    lam_ratio: String(settings.thresholds.lam_ratio),
    edge_threshold: String(settings.thresholds.edge_threshold),
  };
}

function validateThresholdDraft(
  draft: ThresholdDraft,
): { values: QCThresholds | null; errors: string[] } {
  const errors: string[] = [];
  const parsed: Partial<QCThresholds> = {};
  for (const field of THRESHOLD_FIELDS) {
    const raw = draft[field.key].trim();
    const value = Number(raw);
    if (raw === '' || !Number.isFinite(value) || value < field.min || value > field.max) {
      errors.push(field.message);
      continue;
    }
    parsed[field.key] = value;
  }
  if (errors.length > 0) return { values: null, errors };
  return { values: parsed as QCThresholds, errors: [] };
}

function issueKey(issue: Pick<QCIssue, 'series' | 'frame' | 'vertebra' | 'kind'>): string {
  return `${issue.series}|${issue.frame}|${issue.vertebra}|${issue.kind}`;
}

export function QcDialog({
  subject,
  series = null,
  seriesList = [],
  repeatActive,
  onClose,
  loadIssues,
  onJump,
  onOpenCurves,
}: QcDialogProps) {
  const [response, setResponse] = useState<QCResponse | null>(null);
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState<string | null>(null);
  const [seriesFilter, setSeriesFilter] = useState('all');
  const [kindFilter, setKindFilter] = useState('all');
  const requestIdRef = useRef(0);
  const idPrefix = useId();

  const [settingsOpen, setSettingsOpen] = useState(false);
  const [settings, setSettings] = useState<QCSettingsResponse | null>(null);
  const [settingsLoading, setSettingsLoading] = useState(false);
  const [settingsLoadError, setSettingsLoadError] = useState<string | null>(null);
  const [draft, setDraft] = useState<ThresholdDraft>(EMPTY_DRAFT);
  const [savingSettings, setSavingSettings] = useState(false);
  const [settingsActionError, setSettingsActionError] = useState<string | null>(null);
  const [settingsNotice, setSettingsNotice] = useState<string | null>(null);
  const [confirmClear, setConfirmClear] = useState(false);
  const [clearingIgnored, setClearingIgnored] = useState(false);
  const settingsRequestRef = useRef(0);

  const [ignoreBusyKey, setIgnoreBusyKey] = useState<string | null>(null);
  const [ignoreNotice, setIgnoreNotice] = useState<string | null>(null);
  const [ignoreError, setIgnoreError] = useState<string | null>(null);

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

  useEffect(
    () => () => {
      settingsRequestRef.current += 1;
    },
    [],
  );

  const loadSettings = useCallback(async () => {
    const token = settingsRequestRef.current + 1;
    settingsRequestRef.current = token;
    setSettingsLoading(true);
    setSettingsLoadError(null);
    try {
      const result = await fetchQcSettings(subject);
      if (token !== settingsRequestRef.current) return;
      setSettings(result);
      setDraft(draftsFromSettings(result));
    } catch (err) {
      if (token !== settingsRequestRef.current) return;
      setSettingsLoadError(safeErrorMessage(err));
    } finally {
      if (token === settingsRequestRef.current) setSettingsLoading(false);
    }
  }, [subject]);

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
  const ignoredCount = settings
    ? settings.ignored?.length ?? 0
    : response?.ignored_count ?? 0;
  const truncated = Boolean(response?.truncated);
  const countText = loading
    ? '扫描中…'
    : error
      ? '扫描失败'
      : `共 ${total} 条可疑记录${filtered.length !== issues.length ? ` · 当前筛选 ${filtered.length} 条` : ''}`;
  const valueHeader = qcValueColumnLabel(filtered);

  const handleSeriesChange = (next: string) => {
    setSeriesFilter(next);
    void load(next);
  };

  const handleToggleSettings = () => {
    const next = !settingsOpen;
    setSettingsOpen(next);
    if (next) {
      setSettingsActionError(null);
      setSettingsNotice(null);
      if (settings) {
        setDraft(draftsFromSettings(settings));
      } else {
        void loadSettings();
      }
    }
  };

  const handleDraftChange = (key: keyof QCThresholds, value: string) => {
    setDraft((current) => ({ ...current, [key]: value }));
    setSettingsActionError(null);
    setSettingsNotice(null);
  };

  const handleSaveSettings = async () => {
    if (savingSettings || clearingIgnored) return;
    const validation = validateThresholdDraft(draft);
    if (!validation.values) {
      setSettingsActionError(validation.errors.join('；'));
      setSettingsNotice(null);
      return;
    }
    setSavingSettings(true);
    setSettingsActionError(null);
    setSettingsNotice(null);
    try {
      const result = await updateQcSettings({
        subject,
        thresholds: validation.values,
      });
      setSettings(result);
      setDraft(draftsFromSettings(result));
      setSettingsNotice('已保存规则');
      setIgnoreNotice(null);
      void load();
    } catch (err) {
      setSettingsActionError(safeErrorMessage(err));
    } finally {
      setSavingSettings(false);
    }
  };

  const handleClearIgnored = async () => {
    if (clearingIgnored) return;
    setClearingIgnored(true);
    setSettingsActionError(null);
    setSettingsNotice(null);
    try {
      const result = await clearIgnoredQcIssues({ subject });
      setSettings(result);
      setSettingsNotice('已清除全部忽略');
      setIgnoreNotice(null);
      setIgnoreError(null);
      void load();
    } catch (err) {
      setSettingsActionError(safeErrorMessage(err));
    } finally {
      setClearingIgnored(false);
    }
  };

  const handleIgnore = async (issue: QCIssue) => {
    if (ignoreBusyKey !== null) return;
    const key = issueKey(issue);
    setIgnoreBusyKey(key);
    setIgnoreError(null);
    setIgnoreNotice(null);
    try {
      const result = await ignoreQcIssue({
        subject,
        series: issue.series,
        frame: issue.frame,
        vertebra: issue.vertebra,
        kind: issue.kind,
      });
      setSettings(result);
      setIgnoreNotice(
        `已忽略 ${issue.series} · ${issue.frame} · ${issue.vertebra} · ${qcKindLabel(issue.kind)}`,
      );
      void load();
    } catch (err) {
      setIgnoreError(safeErrorMessage(err));
    } finally {
      setIgnoreBusyKey(null);
    }
  };

  const settingsPanelId = `${idPrefix}-qc-settings`;
  const ignoredList = settings?.ignored ?? [];

  return (
    <>
      <Modal
        title={`可疑帧检查 · ${subject}`}
        onClose={onClose}
        width={840}
        className="qc-modal"
      >
        <div className="qc-toolbar">
          <div className="qc-toolbar-status">
            {repeatActive ? (
              <span className="chip chip-repeat">
                盲标 {repeatActive} · 仅检查该副本标注
              </span>
            ) : null}
            <span className="muted-inline qc-count">{countText}</span>
            {ignoredCount > 0 ? (
              <span className="chip chip-muted qc-ignored-count">
                已忽略 {ignoredCount} 条
              </span>
            ) : null}
          </div>
          <span className="modal-actions-spacer" />
          <div className="qc-toolbar-controls">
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
            <button
              type="button"
              className={`btn btn-sm ${settingsOpen ? 'is-active' : ''}`}
              aria-expanded={settingsOpen}
              aria-controls={settingsPanelId}
              onClick={handleToggleSettings}
            >
              <Icon name="settings" size={13} /> 规则设置
            </button>
            {onOpenCurves ? (
              <button type="button" className="btn btn-sm" onClick={onOpenCurves}>
                <Icon name="chart" size={13} /> 角度曲线
              </button>
            ) : null}
          </div>
        </div>

        {ignoreError ? (
          <div className="dialog-error qc-action-error" role="alert">
            <span>{ignoreError}</span>
            <button
              type="button"
              className="btn btn-xs"
              onClick={() => setIgnoreError(null)}
            >
              关闭
            </button>
          </div>
        ) : null}
        {ignoreNotice ? (
          <div className="qc-notice" role="status">
            <Icon name="check" size={13} /> {ignoreNotice}
          </div>
        ) : null}

        {settingsOpen ? (
          <section
            id={settingsPanelId}
            className="qc-settings-panel"
            aria-label="质控规则设置"
          >
            <div className="qc-settings-head">
              <div className="qc-settings-title">
                <Icon name="settings" size={14} />
                <span>阈值与忽略</span>
              </div>
              <span className="qc-settings-ignored">
                已忽略 {ignoredCount} 条
              </span>
            </div>

            {settingsLoading && !settings ? (
              <div className="dialog-loading qc-settings-loading">
                <span className="spinner spinner-sm" /> 正在读取规则设置…
              </div>
            ) : settingsLoadError && !settings ? (
              <div className="dialog-error" role="alert">
                <span>{settingsLoadError}</span>
                <button
                  type="button"
                  className="btn btn-xs"
                  onClick={() => void loadSettings()}
                >
                  重试
                </button>
              </div>
            ) : settings ? (
              <>
                <div className="qc-settings-grid">
                  {THRESHOLD_FIELDS.map((field) => {
                    const inputId = `${settingsPanelId}-${field.key}`;
                    const label = `${field.label}${field.unit ? ` (${field.unit})` : ''}`;
                    return (
                      <label
                        key={field.key}
                        className="qc-settings-field"
                        htmlFor={inputId}
                      >
                        <span className="field-label">{label}</span>
                        <input
                          id={inputId}
                          name={field.key}
                          className="text-input"
                          type="number"
                          inputMode="decimal"
                          min={field.min}
                          max={field.max}
                          step={field.step}
                          value={draft[field.key]}
                          aria-label={label}
                          disabled={savingSettings || clearingIgnored}
                          onChange={(event) =>
                            handleDraftChange(field.key, event.target.value)
                          }
                        />
                      </label>
                    );
                  })}
                </div>
                <div className="qc-ignored-block">
                  <div className="qc-ignored-head">
                    <span className="qc-ignored-title">已忽略条目</span>
                    <span className="qc-ignored-count">{ignoredList.length}</span>
                  </div>
                  {ignoredList.length === 0 ? (
                    <div className="qc-ignored-empty">暂无忽略条目</div>
                  ) : (
                    <ul className="qc-ignored-list" aria-label="已忽略条目">
                      {ignoredList.map((item, index) => (
                        <li
                          key={`${item.series}-${item.frame}-${item.vertebra}-${item.kind}-${index}`}
                          className="qc-ignored-item"
                          title={item.note || undefined}
                        >
                          <span className="qc-ignored-main">
                            {item.series} · {item.frame} · {item.vertebra} ·{' '}
                            {qcKindLabel(item.kind)}
                          </span>
                          <span className="qc-ignored-time">
                            {formatHistoryTime(item.created_at)}
                          </span>
                        </li>
                      ))}
                    </ul>
                  )}
                </div>
                {settingsActionError ? (
                  <div className="dialog-error qc-settings-error" role="alert">
                    {settingsActionError}
                  </div>
                ) : null}
                {settingsNotice ? (
                  <div className="qc-notice" role="status">
                    <Icon name="check" size={13} /> {settingsNotice}
                  </div>
                ) : null}
                <div className="qc-settings-actions">
                  <button
                    type="button"
                    className="btn btn-sm btn-danger-ghost"
                    disabled={
                      ignoredList.length === 0 || clearingIgnored || savingSettings
                    }
                    onClick={() => setConfirmClear(true)}
                  >
                    {clearingIgnored ? '正在清除…' : '清除全部忽略'}
                  </button>
                  <span className="modal-actions-spacer" />
                  <button
                    type="button"
                    className="btn btn-sm btn-primary"
                    disabled={savingSettings || clearingIgnored || settingsLoading}
                    onClick={() => void handleSaveSettings()}
                  >
                    {savingSettings ? '正在保存…' : '保存规则'}
                  </button>
                </div>
              </>
            ) : (
              <div className="dialog-empty qc-settings-empty">暂无规则设置</div>
            )}
          </section>
        ) : null}

        {truncated ? (
          <div
            className="dialog-warning qc-truncated"
            role="status"
            title="请按序列筛选缩小范围后重新扫描"
          >
            结果已截断：已载入 {issues.length} / 共 {total} 条，请按序列筛选后重扫。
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
          <div className="dialog-empty qc-empty">
            <Icon name="qc" size={22} />
            <span>未发现可疑帧</span>
          </div>
        ) : filtered.length === 0 ? (
          <div className="dialog-empty qc-empty">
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
                {filtered.map((issue, index) => {
                  const key = issueKey(issue);
                  const rowIgnoring = ignoreBusyKey === key;
                  const referenceText = formatQcReference(issue.reference);
                  const messageText = formatQcMessage(issue);
                  return (
                    <tr
                      key={`${issue.series}-${issue.frame}-${issue.vertebra}-${issue.kind}-${index}`}
                      title="双击跳转到该帧"
                      onDoubleClick={() => {
                        onJump(issue);
                        onClose();
                      }}
                    >
                      <td className="cell-muted" title={issue.series}>
                        {issue.series}
                      </td>
                      <td className="cell-mono">{issue.frame}</td>
                      <td className="cell-strong">{issue.vertebra}</td>
                      <td>
                        <span className="qc-kind-badge">
                          {qcKindLabel(issue.kind)}
                        </span>
                      </td>
                      <td className="num-right cell-num">
                        {formatQcValue(issue)}
                      </td>
                      <td
                        className="cell-muted"
                        title={referenceText === '—' ? undefined : referenceText}
                      >
                        {referenceText}
                      </td>
                      <td
                        className="cell-message"
                        title={messageText === '—' ? undefined : messageText}
                      >
                        {messageText}
                      </td>
                      <td className="cell-action">
                        <div className="qc-row-actions">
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
                          <button
                            type="button"
                            className="btn btn-xs"
                            disabled={ignoreBusyKey !== null}
                            onClick={(event) => {
                              event.stopPropagation();
                              void handleIgnore(issue);
                            }}
                          >
                            {rowIgnoring ? '忽略中…' : '忽略'}
                          </button>
                        </div>
                      </td>
                    </tr>
                  );
                })}
              </tbody>
            </table>
          </div>
        )}
      </Modal>

      {confirmClear && settings ? (
        <ConfirmDialog
          title="清除全部忽略？"
          message={`将清除 ${ignoredList.length} 条已忽略记录；重新扫描时会再次提示这些疑点。`}
          confirmLabel="确认清除"
          danger
          onCancel={() => setConfirmClear(false)}
          onConfirm={() => {
            setConfirmClear(false);
            void handleClearIgnored();
          }}
        />
      ) : null}
    </>
  );
}
