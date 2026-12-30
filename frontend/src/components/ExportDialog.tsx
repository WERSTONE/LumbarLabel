import { useCallback, useEffect, useMemo, useRef, useState } from 'react';
import {
  errorMessage,
  fetchExportHistory,
  fetchFrames,
  fetchSeries,
  safeErrorMessage,
} from '../api/client';
import type {
  ExportFormat,
  ExportHistoryEntry,
  ExportScope,
  ExportSummary,
  FrameInfo,
  SeriesInfo,
} from '../api/types';
import {
  describeExportHistoryScope,
  describeExportScope,
  displayHistoryFilename,
  EXPORT_FORMAT_LABELS,
  EXPORT_SCOPE_MODE_OPTIONS,
  formatExportTime,
  readExportPreset,
  writeExportPreset,
  type ExportPreset,
  type ExportScopeMode,
} from '../lib/exportPreset';
import { Dropdown } from './Dropdown';
import { Icon } from './Icons';
import { Modal } from './Modal';

interface ExportDialogProps {
  subject: string;
  repeatActive?: string | null;
  onClose: () => void;
  onExport: (
    format: ExportFormat,
    confirmedOnly: boolean,
    scope?: ExportScope,
  ) => Promise<string | null>;
  onLoadSummary: (scope?: ExportScope) => Promise<ExportSummary>;
}

const FORMATS: Array<{
  format: ExportFormat;
  title: string;
  description: string;
  detail: string;
  action: string;
}> = [
  {
    format: 'csv',
    title: '测量表 (CSV)',
    description: '测量指标、状态与质控字段（ZIP 内含 CSV）。',
    detail: '导出全部序列/帧的测量指标、状态与质控字段（ZIP 包内含 CSV）。',
    action: '下载 CSV ZIP',
  },
  {
    format: 'labelme',
    title: 'LabelMe JSON',
    description: '按帧导出多边形/轮廓标注（ZIP）。',
    detail: '按帧导出多边形/轮廓标注，便于通用标注工具查看（ZIP 包）。',
    action: '下载 LabelMe ZIP',
  },
  {
    format: 'branches',
    title: '动作分支 (CSV)',
    description: '动作分支、α 角度与归一化进度 u（ZIP 内含 CSV）。',
    detail: '导出动作分支、α 角度与归一化进度 u（ZIP 包内含 CSV）。',
    action: '下载分支 ZIP',
  },
  {
    format: 'all',
    title: '全部结果 (ZIP)',
    description: '测量 CSV、LabelMe、动作分支与 summary.json。',
    detail: '包含测量 CSV、LabelMe、动作分支与汇总报告（summary.json）。',
    action: '下载全部 ZIP',
  },
  {
    format: 'qc_report',
    title: '质控报告 (HTML)',
    description:
      '全对象质控汇总；不应用“仅导出已确认记录”过滤，不受导出范围影响。',
    detail:
      '导出帧/记录统计、可疑帧 QC 列表与盲标重复性汇总（HTML，可打印；不应用“仅导出已确认记录”过滤）。质控报告始终覆盖整个对象，不受导出范围影响。',
    action: '下载质控报告',
  },
];

interface FramesState {
  status: 'idle' | 'loading' | 'ready' | 'error';
  frames: FrameInfo[];
  error?: string;
}

interface HistoryState {
  status: 'loading' | 'ready' | 'error';
  entries: ExportHistoryEntry[];
  error?: string;
}

function frameValue(frame: FrameInfo): string {
  return frame.stem || frame.name;
}

function frameLabel(frame: FrameInfo): string {
  return frame.stem || frame.name;
}

function resolveFrameValue(frames: FrameInfo[], wanted?: string): string {
  if (!wanted) return '';
  const match = frames.find(
    (frame) =>
      frameValue(frame) === wanted || frame.name === wanted || frame.stem === wanted,
  );
  return match ? frameValue(match) : '';
}

export function ExportDialog({
  subject,
  repeatActive,
  onClose,
  onExport,
  onLoadSummary,
}: ExportDialogProps) {
  const [initialPreset] = useState<ExportPreset | null>(() => readExportPreset(subject));
  const [busy, setBusy] = useState<ExportFormat | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [summary, setSummary] = useState<ExportSummary | null>(null);
  const [summaryLoading, setSummaryLoading] = useState(true);
  const [summaryError, setSummaryError] = useState<string | null>(null);
  const [confirmedOnly, setConfirmedOnly] = useState(
    initialPreset?.confirmedOnly ?? false,
  );
  const [scopeMode, setScopeMode] = useState<ExportScopeMode>('all');
  const [series, setSeries] = useState('');
  const [frameStart, setFrameStart] = useState('');
  const [frameEnd, setFrameEnd] = useState('');
  const [hydrated, setHydrated] = useState(false);
  const [seriesList, setSeriesList] = useState<SeriesInfo[]>([]);
  const [seriesLoading, setSeriesLoading] = useState(false);
  const [seriesError, setSeriesError] = useState<string | null>(null);
  const [seriesNonce, setSeriesNonce] = useState(0);
  const [framesState, setFramesState] = useState<FramesState>({
    status: 'idle',
    frames: [],
  });
  const [framesNonce, setFramesNonce] = useState(0);
  const [historyState, setHistoryState] = useState<HistoryState>({
    status: 'loading',
    entries: [],
  });
  const summaryReqRef = useRef(0);
  const presetAppliedRef = useRef(false);
  const pendingFramesRef = useRef<{ start: string; end: string } | null>(null);

  const exportBlocked = Boolean(repeatActive);

  const applyInitialPreset = useCallback(
    (list: SeriesInfo[]) => {
      if (presetAppliedRef.current) return;
      presetAppliedRef.current = true;
      if (initialPreset) {
        setConfirmedOnly(initialPreset.confirmedOnly);
        const names = new Set(list.map((item) => item.name));
        const wantedSeries =
          initialPreset.series && names.has(initialPreset.series)
            ? initialPreset.series
            : '';
        if (wantedSeries && initialPreset.scopeMode === 'series') {
          setSeries(wantedSeries);
          setScopeMode('series');
        } else if (wantedSeries && initialPreset.scopeMode === 'range') {
          setSeries(wantedSeries);
          setScopeMode('range');
          pendingFramesRef.current = {
            start: initialPreset.frameStart,
            end: initialPreset.frameEnd,
          };
        } else {
          setSeries('');
          setScopeMode('all');
        }
      }
      setHydrated(true);
    },
    [initialPreset],
  );

  useEffect(() => {
    if (exportBlocked) {
      applyInitialPreset([]);
      return;
    }
    let cancelled = false;
    setSeriesLoading(true);
    setSeriesError(null);
    void fetchSeries(subject)
      .then((response) => {
        if (cancelled) return;
        const list = Array.isArray(response?.series)
          ? response.series.filter((item) => Boolean(item?.name))
          : [];
        setSeriesList(list);
        applyInitialPreset(list);
      })
      .catch((loadError: unknown) => {
        if (cancelled) return;
        setSeriesError(safeErrorMessage(loadError));
        applyInitialPreset([]);
      })
      .finally(() => {
        if (!cancelled) setSeriesLoading(false);
      });
    return () => {
      cancelled = true;
    };
  }, [subject, exportBlocked, seriesNonce, applyInitialPreset]);

  useEffect(() => {
    if (scopeMode === 'all') return;
    if (seriesLoading || seriesError) return;
    if (seriesList.length === 0) {
      if (series) setSeries('');
      return;
    }
    if (!series || !seriesList.some((item) => item.name === series)) {
      setSeries(seriesList[0].name);
    }
  }, [scopeMode, series, seriesList, seriesLoading, seriesError]);

  useEffect(() => {
    if (scopeMode !== 'range' || !series) {
      setFramesState((previous) =>
        previous.status === 'idle' && previous.frames.length === 0
          ? previous
          : { status: 'idle', frames: [] },
      );
      return;
    }
    let cancelled = false;
    setFramesState({ status: 'loading', frames: [] });
    void fetchFrames({ subject, series, limit: 5000 })
      .then((response) => {
        if (cancelled) return;
        const list = Array.isArray(response?.frames) ? response.frames : [];
        setFramesState({ status: 'ready', frames: list });
        const pending = pendingFramesRef.current;
        pendingFramesRef.current = null;
        const first = list.length > 0 ? frameValue(list[0]) : '';
        const last = list.length > 0 ? frameValue(list[list.length - 1]) : '';
        const pendingStart = resolveFrameValue(list, pending?.start);
        const pendingEnd = resolveFrameValue(list, pending?.end);
        setFrameStart((previous) => {
          if (pendingStart) return pendingStart;
          const resolved = resolveFrameValue(list, previous);
          return resolved || first;
        });
        setFrameEnd((previous) => {
          if (pendingEnd) return pendingEnd;
          const resolved = resolveFrameValue(list, previous);
          return resolved || last;
        });
      })
      .catch((loadError: unknown) => {
        if (cancelled) return;
        setFramesState({
          status: 'error',
          frames: [],
          error: safeErrorMessage(loadError),
        });
      });
    return () => {
      cancelled = true;
    };
  }, [subject, series, scopeMode, framesNonce]);

  useEffect(() => {
    if (!hydrated) return;
    writeExportPreset(subject, {
      confirmedOnly,
      scopeMode,
      series,
      frameStart,
      frameEnd,
    });
  }, [hydrated, subject, confirmedOnly, scopeMode, series, frameStart, frameEnd]);

  const frames = framesState.frames;
  const startIndex = frames.findIndex((frame) => frameValue(frame) === frameStart);
  const endIndex = frames.findIndex((frame) => frameValue(frame) === frameEnd);
  const rangeInvalid =
    scopeMode === 'range' &&
    framesState.status === 'ready' &&
    frameStart !== '' &&
    frameEnd !== '' &&
    startIndex >= 0 &&
    endIndex >= 0 &&
    startIndex > endIndex;

  const { scope, scopeBlockReason } = useMemo(() => {
    if (scopeMode === 'all') {
      return { scope: undefined as ExportScope | undefined, scopeBlockReason: null };
    }
    if (seriesLoading) {
      return { scope: undefined, scopeBlockReason: '正在载入序列列表…' };
    }
    if (seriesError) {
      return { scope: undefined, scopeBlockReason: '序列列表加载失败' };
    }
    if (!series) {
      return { scope: undefined, scopeBlockReason: '请选择序列' };
    }
    if (scopeMode === 'series') {
      return { scope: { series } as ExportScope, scopeBlockReason: null };
    }
    if (framesState.status === 'loading' || framesState.status === 'idle') {
      return { scope: undefined, scopeBlockReason: '正在读取帧列表…' };
    }
    if (framesState.status === 'error') {
      return { scope: undefined, scopeBlockReason: '帧列表加载失败' };
    }
    if (frames.length === 0) {
      return { scope: undefined, scopeBlockReason: '该序列没有可用帧' };
    }
    if (!frameStart || !frameEnd) {
      return { scope: undefined, scopeBlockReason: '请选择起止帧' };
    }
    if (rangeInvalid) {
      return { scope: undefined, scopeBlockReason: '起始帧不能晚于结束帧' };
    }
    return {
      scope: {
        series,
        frame_start: frameStart,
        frame_end: frameEnd,
      } as ExportScope,
      scopeBlockReason: null,
    };
  }, [
    scopeMode,
    seriesLoading,
    seriesError,
    series,
    framesState.status,
    frames,
    frameStart,
    frameEnd,
    rangeInvalid,
  ]);

  const loadSummary = useCallback(
    async (targetScope?: ExportScope) => {
      const requestId = summaryReqRef.current + 1;
      summaryReqRef.current = requestId;
      setSummaryLoading(true);
      setSummaryError(null);
      try {
        const result = await onLoadSummary(targetScope);
        if (requestId !== summaryReqRef.current) return;
        setSummary(result);
      } catch (err) {
        if (requestId !== summaryReqRef.current) return;
        setSummary(null);
        setSummaryError(errorMessage(err));
      } finally {
        if (requestId === summaryReqRef.current) setSummaryLoading(false);
      }
    },
    [onLoadSummary],
  );

  useEffect(() => {
    if (exportBlocked) {
      summaryReqRef.current += 1;
      setSummary(null);
      setSummaryError(null);
      setSummaryLoading(false);
      return;
    }
    if (!hydrated) return;
    if (scopeBlockReason) {
      summaryReqRef.current += 1;
      setSummary(null);
      setSummaryError(null);
      setSummaryLoading(false);
      return;
    }
    void loadSummary(scope);
  }, [exportBlocked, hydrated, scopeBlockReason, scope, loadSummary]);

  const loadHistory = useCallback(async () => {
    setHistoryState((previous) => ({
      status: 'loading',
      entries: previous.entries,
    }));
    try {
      const response = await fetchExportHistory(subject, 10);
      setHistoryState({
        status: 'ready',
        entries: Array.isArray(response?.entries) ? response.entries : [],
      });
    } catch (loadError) {
      setHistoryState({
        status: 'error',
        entries: [],
        error: safeErrorMessage(loadError),
      });
    }
  }, [subject]);

  useEffect(() => {
    void loadHistory();
  }, [loadHistory]);

  const baseActionsDisabled = busy !== null || exportBlocked || !hydrated;
  const standardActionsDisabled =
    baseActionsDisabled ||
    summaryLoading ||
    Boolean(summaryError) ||
    Boolean(scopeBlockReason);
  const qcReportDisabled = baseActionsDisabled;

  const changeScopeMode = (next: ExportScopeMode) => {
    if (busy !== null || exportBlocked) return;
    setScopeMode(next);
    if (next !== 'all' && !series && seriesList.length > 0) {
      setSeries(seriesList[0].name);
    }
  };

  const resetScope = () => {
    if (busy !== null || exportBlocked) return;
    pendingFramesRef.current = null;
    setScopeMode('all');
    setSeries('');
    setFrameStart('');
    setFrameEnd('');
    setFramesState((previous) =>
      previous.status === 'idle' && previous.frames.length === 0
        ? previous
        : { status: 'idle', frames: [] },
    );
  };

  const handleExport = async (format: ExportFormat) => {
    if (busy || exportBlocked || !hydrated) return;
    if (
      format !== 'qc_report' &&
      (summaryLoading || Boolean(summaryError) || Boolean(scopeBlockReason))
    ) {
      return;
    }
    setBusy(format);
    setError(null);
    try {
      const result =
        format === 'qc_report'
          ? await onExport(format, confirmedOnly)
          : await onExport(format, confirmedOnly, scope);
      if (result) {
        setError(result);
        return;
      }
      onClose();
    } catch (exportError) {
      setError(errorMessage(exportError));
    } finally {
      setBusy(null);
    }
  };

  const frameOptions = useMemo(() => {
    const seen = new Set<string>();
    const options: Array<{ value: string; label: string }> = [];
    for (const frame of frames) {
      const value = frameValue(frame);
      if (!value || seen.has(value)) continue;
      seen.add(value);
      options.push({ value, label: frameLabel(frame) });
    }
    return options;
  }, [frames]);

  const scopeSummaryText =
    scopeMode === 'all' ? '全部序列' : describeExportScope(scope);
  const scopeControlsDisabled = busy !== null || exportBlocked;

  return (
    <Modal
      title={`导出结果 · ${subject}`}
      onClose={onClose}
      width={540}
      className="export-modal"
      closeDisabled={busy !== null}
    >
      {repeatActive ? (
        <div className="dialog-warning export-blocked" role="alert">
          <Icon name="alert" size={13} />
          <span>盲标模式下不可导出主标注，请先退出盲标。</span>
        </div>
      ) : null}

      <section className="export-scope" aria-label="导出范围">
        <div className="export-scope-head">
          <span className="field-label">导出范围</span>
          {scopeMode !== 'all' ? (
            <button
              type="button"
              className="link-btn export-scope-reset"
              disabled={scopeControlsDisabled}
              onClick={resetScope}
            >
              重置范围
            </button>
          ) : null}
        </div>
        <div
          className="export-scope-modes"
          role="group"
          aria-label="导出范围模式"
        >
          {EXPORT_SCOPE_MODE_OPTIONS.map((option) => (
            <button
              key={option.value}
              type="button"
              className={`export-scope-mode ${
                scopeMode === option.value ? 'is-active' : ''
              }`}
              aria-pressed={scopeMode === option.value}
              disabled={scopeControlsDisabled}
              onClick={() => changeScopeMode(option.value)}
            >
              {option.label}
            </button>
          ))}
        </div>

        {scopeMode !== 'all' ? (
          <div className="export-scope-fields">
            <div className="field export-scope-field">
              <span className="field-label">序列</span>
              {seriesLoading ? (
                <div className="export-scope-loading" role="status">
                  <span className="spinner spinner-sm" /> 正在载入序列…
                </div>
              ) : seriesError ? (
                <div className="export-scope-error" role="alert">
                  <span>序列列表加载失败：{seriesError}</span>
                  <button
                    type="button"
                    className="btn btn-xs"
                    onClick={() => setSeriesNonce((value) => value + 1)}
                  >
                    重试序列
                  </button>
                </div>
              ) : seriesList.length === 0 ? (
                <div className="dialog-hint">该对象没有可用序列。</div>
              ) : (
                <Dropdown
                  value={series}
                  options={seriesList.map((item) => ({
                    value: item.name,
                    label: item.name,
                  }))}
                  onChange={(value) => {
                    if (scopeControlsDisabled) return;
                    setSeries(value);
                    if (scopeMode === 'range') {
                      pendingFramesRef.current = null;
                      setFrameStart('');
                      setFrameEnd('');
                    }
                  }}
                  ariaLabel="选择导出序列"
                  disabled={scopeControlsDisabled}
                  size="sm"
                  className="export-scope-dropdown"
                />
              )}
            </div>

            {scopeMode === 'range' ? (
              framesState.status === 'loading' || framesState.status === 'idle' ? (
                <div className="export-scope-loading" role="status">
                  <span className="spinner spinner-sm" /> 正在读取帧列表…
                </div>
              ) : framesState.status === 'error' ? (
                <div className="export-scope-error" role="alert">
                  <span>帧列表加载失败：{framesState.error}</span>
                  <button
                    type="button"
                    className="btn btn-xs"
                    onClick={() => setFramesNonce((value) => value + 1)}
                  >
                    重试帧列表
                  </button>
                </div>
              ) : frames.length === 0 ? (
                <div className="dialog-hint">该序列没有可用帧。</div>
              ) : (
                <div className="export-scope-range">
                  <div className="field export-scope-field">
                    <span className="field-label">起始帧</span>
                    <Dropdown
                      value={frameStart}
                      options={frameOptions}
                      onChange={setFrameStart}
                      ariaLabel="选择起始帧"
                      disabled={scopeControlsDisabled}
                      size="sm"
                      className="export-scope-dropdown"
                    />
                  </div>
                  <div className="field export-scope-field">
                    <span className="field-label">结束帧</span>
                    <Dropdown
                      value={frameEnd}
                      options={frameOptions}
                      onChange={setFrameEnd}
                      ariaLabel="选择结束帧"
                      disabled={scopeControlsDisabled}
                      size="sm"
                      className="export-scope-dropdown"
                    />
                  </div>
                </div>
              )
            ) : null}

            {scopeBlockReason ? (
              <div
                className={`export-scope-hint ${
                  rangeInvalid ? 'is-error' : ''
                }`}
                role={rangeInvalid ? 'alert' : 'status'}
              >
                {scopeBlockReason}
              </div>
            ) : null}
          </div>
        ) : null}
      </section>

      <div className="export-preflight" aria-live="polite">
        <div className="export-preflight-scope">
          当前范围预检（质控报告不受范围影响，始终导出全对象全部帧）
        </div>
        {summaryLoading ? (
          <div className="export-preflight-loading" role="status">
            <span className="spinner spinner-sm" /> 正在统计导出范围…
          </div>
        ) : summaryError ? (
          <div className="export-preflight-error" role="alert">
            <span>{summaryError}</span>
            <button
              type="button"
              className="btn btn-xs"
              onClick={() => void loadSummary(scope)}
            >
              <Icon name="refresh" size={12} /> 重试
            </button>
          </div>
        ) : summary ? (
          <>
            {scopeMode !== 'all' ? (
              <div className="export-preflight-scope">
                当前统计范围：{scopeSummaryText}
              </div>
            ) : null}
            <div className="export-preflight-grid">
              <div
                className="export-preflight-cell"
                title="整帧确认指 6/6 椎体均已确认的帧；已确认记录按测量/缺失逐条统计。"
              >
                <span className="metric-label">帧</span>
                <strong>{summary.frames.total}</strong>
                <span className="export-preflight-sub">
                  整帧确认 {summary.frames.confirmed} · 部分标注 {summary.frames.partial} · 草稿{' '}
                  {summary.frames.draft} · 未标注 {summary.frames.none}
                </span>
              </div>
              <div className="export-preflight-cell">
                <span className="metric-label">测量记录</span>
                <strong>{summary.measurements.total}</strong>
                <span className="export-preflight-sub">
                  已确认记录 {summary.measurements.confirmed} · 草稿 {summary.measurements.draft}
                </span>
              </div>
              <div className="export-preflight-cell">
                <span className="metric-label">缺失记录</span>
                <strong>{summary.missing.total}</strong>
                <span className="export-preflight-sub">
                  已确认记录 {summary.missing.confirmed} · 草稿 {summary.missing.draft}
                </span>
              </div>
              <div className="export-preflight-cell">
                <span className="metric-label">AI 草稿</span>
                <strong>{summary.ai_drafts_total}</strong>
                <span className="export-preflight-sub">
                  含 AI 草稿 {summary.frames.with_ai_drafts} 帧待复核
                </span>
              </div>
            </div>
            {summary.drafts_total > 0 ? (
              <div className="dialog-warning export-warning">
                <Icon name="alert" size={13} />
                <span>
                  {confirmedOnly
                    ? `仅导出已确认：排除 ${summary.drafts_total} 条草稿（AI ${summary.ai_drafts_total} 条）；摘要仍含全部记录。`
                    : `${summary.drafts_total} 条草稿（AI ${summary.ai_drafts_total} 条）；导出保留草稿状态，不会自动确认。`}
                </span>
              </div>
            ) : (
              <div className="dialog-hint export-ok">无草稿记录。</div>
            )}
            <div className="export-preflight-note">
              仅统计主标注；不含盲标副本与未保存调整。
            </div>
          </>
        ) : null}
      </div>

      <div className="export-toggle-row">
        <span>仅导出已确认记录</span>
        <button
          type="button"
          role="switch"
          aria-checked={confirmedOnly}
          aria-label="仅导出已确认记录"
          className={`settings-switch ${confirmedOnly ? 'is-on' : ''}`}
          data-autofocus
          disabled={busy !== null || exportBlocked || !hydrated}
          onClick={() => setConfirmedOnly((value) => !value)}
        >
          <span className="settings-switch-thumb" />
        </button>
      </div>
      {confirmedOnly ? (
        <div className="export-toggle-note">
          “仅导出已确认记录”不作用于质控报告；质控报告始终覆盖全对象全部记录（含草稿），不受导出范围影响。
        </div>
      ) : null}

      <div className="export-list">
        {FORMATS.map((item) => (
          <button
            key={item.format}
            type="button"
            className="export-option"
            disabled={
              item.format === 'qc_report'
                ? qcReportDisabled
                : standardActionsDisabled
            }
            title={
              exportBlocked
                ? '盲标模式下不可导出主标注，请先退出盲标'
                : item.format === 'qc_report'
                  ? undefined
                  : scopeBlockReason
                    ? scopeBlockReason
                    : summaryLoading
                      ? '正在统计导出范围…'
                      : summaryError
                        ? '导出前统计失败，请先重试'
                        : undefined
            }
            onClick={() => void handleExport(item.format)}
          >
            <span className="export-option-icon" aria-hidden="true">
              {busy === item.format ? (
                <span className="spinner spinner-sm" />
              ) : (
                <Icon name="download" size={16} />
              )}
            </span>
            <span className="export-option-text">
              <strong>{item.title}</strong>
              <span title={item.detail}>{item.description}</span>
            </span>
            <span className="export-option-action">
              {busy === item.format ? '生成中…' : item.action}
            </span>
          </button>
        ))}
      </div>
      {error ? (
        <div className="dialog-error" role="alert">
          {error}
        </div>
      ) : null}

      <section className="export-history" aria-label="最近导出">
        <div className="export-history-head">
          <span className="field-label">最近导出</span>
          {historyState.status === 'loading' ? (
            <span className="export-history-loading muted-inline">
              <span className="spinner spinner-sm" /> 读取中…
            </span>
          ) : null}
        </div>
        {historyState.status === 'loading' && historyState.entries.length === 0 ? (
          <div className="export-history-empty">正在读取导出历史…</div>
        ) : historyState.status === 'error' ? (
          <div className="export-history-error" role="alert">
            <span>导出历史加载失败：{historyState.error}</span>
            <button type="button" className="btn btn-xs" onClick={() => void loadHistory()}>
              重试
            </button>
          </div>
        ) : historyState.entries.length === 0 ? (
          <div className="export-history-empty">暂无导出记录</div>
        ) : (
          <ul className="export-history-list">
            {historyState.entries.map((entry) => (
              <li key={entry.id} className="export-history-item">
                <div className="export-history-item-head">
                  <span className="export-history-format">
                    {EXPORT_FORMAT_LABELS[entry.format] ?? entry.format}
                  </span>
                  <span className="export-history-time">
                    {formatExportTime(entry.created_at)}
                  </span>
                </div>
                <div
                  className="export-history-file"
                  title={displayHistoryFilename(entry)}
                >
                  {displayHistoryFilename(entry)}
                </div>
                <div className="export-history-meta">
                  <span>{describeExportHistoryScope(entry)}</span>
                  {entry.confirmed_only ? (
                    <span className="chip chip-muted export-history-flag">仅已确认</span>
                  ) : null}
                </div>
              </li>
            ))}
          </ul>
        )}
      </section>
    </Modal>
  );
}
