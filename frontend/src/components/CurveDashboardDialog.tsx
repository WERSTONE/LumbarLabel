import { useEffect, useMemo, useRef, useState } from 'react';
import { VERTEBRAE, type CurvesResponse, type QCIssue, type SeriesInfo } from '../api/types';
import { fetchCurves, safeErrorMessage } from '../api/client';
import {
  buildCurveSeries,
  buildSegmentPath,
  computeYDomain,
  countMeasuredFrames,
  CURVE_METRICS,
  curveColor,
  formatAxisTick,
  formatCurvePointAriaLabel,
  formatMetricValue,
  frameDomain,
  mapIssuesByPoint,
  pickAxisTicks,
  pointKey,
  reviewStateLabel,
  stripFrameExtension,
  vertebraRanges,
  xScale,
  yScale,
  type CurveMetric,
  type CurvePoint,
  type CurveSeries,
} from '../lib/curves';
import { formatQcMessage, formatQcValue, qcKindLabel } from '../state';
import { Dropdown } from './Dropdown';
import { Icon } from './Icons';
import { Modal } from './Modal';

export interface CurveDashboardDialogProps {
  subject: string;
  series: string;
  seriesList: SeriesInfo[];
  repeat?: string | null;
  onClose: () => void;
  onJump: (series: string, frame: string, vertebra?: string) => void;
}

const CHART_WIDTH = 900;
const CHART_HEIGHT = 310;
const CHART_LEFT = 48;
const CHART_RIGHT = 18;
const CHART_TOP = 18;
const CHART_BOTTOM = 36;
const PLOT_WIDTH = CHART_WIDTH - CHART_LEFT - CHART_RIGHT;
const PLOT_HEIGHT = CHART_HEIGHT - CHART_TOP - CHART_BOTTOM;

export function CurveDashboardDialog({
  subject,
  series,
  seriesList,
  repeat,
  onClose,
  onJump,
}: CurveDashboardDialogProps) {
  const [selectedSeries, setSelectedSeries] = useState(series);
  const [response, setResponse] = useState<CurvesResponse | null>(null);
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState<string | null>(null);
  const [metric, setMetric] = useState<CurveMetric>('angle');
  const [reloadNonce, setReloadNonce] = useState(0);
  const [hovered, setHovered] = useState<CurvePoint | null>(null);
  const requestTokenRef = useRef(0);

  useEffect(() => {
    setSelectedSeries(series);
  }, [series]);

  useEffect(() => {
    const token = requestTokenRef.current + 1;
    requestTokenRef.current = token;
    let active = true;
    setLoading(true);
    setError(null);
    fetchCurves({
      subject,
      series: selectedSeries,
      repeat: repeat ?? undefined,
    })
      .then((result) => {
        if (!active || token !== requestTokenRef.current) return;
        setResponse(result);
        setHovered(null);
      })
      .catch((err) => {
        if (!active || token !== requestTokenRef.current) return;
        setResponse(null);
        setError(safeErrorMessage(err));
      })
      .finally(() => {
        if (active && token === requestTokenRef.current) setLoading(false);
      });
    return () => {
      active = false;
    };
  }, [subject, selectedSeries, repeat, reloadNonce]);

  const seriesOptions = useMemo(() => {
    const names: string[] = [];
    const add = (name: string | null | undefined) => {
      if (name && !names.includes(name)) names.push(name);
    };
    for (const item of seriesList) add(item.name);
    add(series);
    add(selectedSeries);
    return names.map((name) => ({ value: name, label: name }));
  }, [selectedSeries, series, seriesList]);

  const frames = response?.frames ?? [];
  const framesKey = response?.frames;
  const vertebrae = response?.vertebrae;
  const curves = useMemo<CurveSeries[]>(
    () => buildCurveSeries(framesKey ?? [], vertebrae, metric),
    [framesKey, vertebrae, metric],
  );
  const issues = useMemo(() => {
    const list = response?.issues ?? [];
    if (!response || !selectedSeries) return list;
    return list.filter((issue) => !issue.series || issue.series === selectedSeries);
  }, [response, selectedSeries]);
  const issueMap = useMemo(() => mapIssuesByPoint(framesKey ?? [], issues), [framesKey, issues]);
  const yDomain = useMemo(() => computeYDomain(curves, metric), [curves, metric]);
  const xDomain = useMemo(() => frameDomain(framesKey ?? []), [framesKey]);
  const xFor = useMemo(
    () => xScale(xDomain, CHART_LEFT, PLOT_WIDTH),
    [xDomain],
  );
  const yFor = useMemo(
    () => yScale(yDomain, CHART_TOP, PLOT_HEIGHT),
    [yDomain],
  );
  const axisFrames = useMemo(() => pickAxisTicks(framesKey ?? [], 6), [framesKey]);
  const measuredFrames = useMemo(() => countMeasuredFrames(framesKey ?? []), [framesKey]);
  const ranges = useMemo(() => vertebraRanges(curves), [curves]);
  const hasData = curves.some((item) => item.points.length > 0);
  const thresholds = response?.thresholds;
  const hoveredX = hovered ? xFor(hovered.index) : null;
  const hoveredY = hovered ? yFor(hovered.value) : null;

  const jumpToPoint = (targetSeries: string, frame: string, vertebra?: string) => {
    onJump(targetSeries, frame, vertebra);
    onClose();
  };

  const handleIssueJump = (issue: QCIssue) => {
    jumpToPoint(issue.series || selectedSeries, issue.frame, issue.vertebra);
  };

  const handlePointJump = (point: CurvePoint) => {
    jumpToPoint(selectedSeries, point.frame, point.vertebra);
  };

  return (
    <Modal
      title={`角度曲线 · ${subject}`}
      onClose={onClose}
      width={920}
      className="curve-dashboard-modal"
    >
      <div className="curve-toolbar">
        <Dropdown
          value={selectedSeries}
          options={seriesOptions}
          onChange={(next) => setSelectedSeries(next)}
          ariaLabel="选择曲线序列"
          size="sm"
          className="curve-series-filter"
          disabled={seriesOptions.length <= 1 || loading}
          dataAutofocus
        />
        <div className="curve-metric-toggle" role="group" aria-label="曲线指标">
          {CURVE_METRICS.map((item) => (
            <button
              key={item.value}
              type="button"
              className={`btn btn-sm ${metric === item.value ? 'is-active' : ''}`}
              aria-pressed={metric === item.value}
              onClick={() => {
                setMetric(item.value);
                setHovered(null);
              }}
            >
              {item.label}
            </button>
          ))}
        </div>
        <span className="modal-actions-spacer" />
        {repeat ? <span className="chip chip-repeat">盲标 {repeat}</span> : null}
        {!loading && response ? (
          <span
            className="muted-inline curve-toolbar-summary"
            title={`${measuredFrames}/${framesKey?.length ?? 0} 帧有测量 · ${issues.length} 条质控疑点`}
          >
            测量 {measuredFrames}/{framesKey?.length ?? 0} · 疑点 {issues.length}
          </span>
        ) : null}
        <button
          type="button"
          className="btn btn-sm"
          disabled={loading}
          title="重新载入曲线"
          onClick={() => setReloadNonce((value) => value + 1)}
        >
          <Icon name="refresh" size={13} /> 刷新
        </button>
      </div>

      <div className="curve-legend" aria-label="椎体图例">
        <div className="curve-legend-levels">
          {VERTEBRAE.map((vertebra) => (
            <span key={vertebra} className="curve-legend-item">
              <span
                className="curve-legend-dot"
                style={{ backgroundColor: curveColor(vertebra) }}
                aria-hidden="true"
              />
              {vertebra}
            </span>
          ))}
        </div>
        <div className="curve-legend-notes">
          <span className="curve-legend-item">
            <span
              className="curve-legend-dot curve-legend-dot-confirmed"
              style={{ backgroundColor: '#64d2ff' }}
              aria-hidden="true"
            />
            已确认
          </span>
          <span className="curve-legend-item">
            <span
              className="curve-legend-dot curve-legend-dot-draft"
              style={{ borderColor: '#64d2ff' }}
              aria-hidden="true"
            />
            草稿
          </span>
          <span className="curve-legend-item">
            <span className="curve-legend-qc" aria-hidden="true" />
            质控疑点
          </span>
        </div>
        {!loading && !error && thresholds ? (
          <div className="curve-threshold-note">
            角度阈值 ±{thresholds.angle_threshold}° · λ 阈值 ±
            {Math.round(thresholds.lam_ratio * 100)}%
          </div>
        ) : null}
      </div>

      {error ? (
        <div className="dialog-error curve-error" role="alert">
          <span>{error}</span>
          <button
            type="button"
            className="btn btn-xs"
            onClick={() => setReloadNonce((value) => value + 1)}
          >
            重试
          </button>
        </div>
      ) : null}

      {loading ? (
        <div className="dialog-loading">
          <span className="spinner spinner-sm" /> 正在载入角度曲线…
        </div>
      ) : error ? null : !response || !hasData ? (
        <div className="dialog-empty curve-empty">
          <Icon name="chart" size={22} />
          <span>该序列尚无测量标注</span>
          <span className="curve-empty-hint">完成测量后显示曲线</span>
        </div>
      ) : (
        <>
          <div className="curve-chart-card">
            <div className="curve-chart-scroll">
              <svg
                className="curve-chart"
                viewBox={`0 0 ${CHART_WIDTH} ${CHART_HEIGHT}`}
                role="img"
                aria-label={`角度曲线：${selectedSeries} 序列${
                  metric === 'angle' ? '角度 θ' : 'λ'
                }指标，共 ${frames.length} 帧`}
              >
                <g className="curve-grid" aria-hidden="true">
                  {yDomain.ticks.map((tick) => {
                    const y = yFor(tick);
                    const zero = metric === 'angle' && Math.abs(tick) < 1e-9;
                    return (
                      <g key={`y-${tick}`}>
                        <line
                          className={`curve-grid-line ${zero ? 'is-zero' : ''}`}
                          x1={CHART_LEFT}
                          x2={CHART_LEFT + PLOT_WIDTH}
                          y1={y}
                          y2={y}
                        />
                        <text
                          className="curve-axis-label curve-y-label"
                          x={CHART_LEFT - 8}
                          y={y + 3.5}
                          textAnchor="end"
                        >
                          {formatAxisTick(tick, metric, yDomain.ticks)}
                        </text>
                      </g>
                    );
                  })}
                  {axisFrames.map((frame) => {
                    const x = xFor(frame.index);
                    return (
                      <g key={`x-${frame.frame}`}>
                        <line
                          className="curve-axis-tick"
                          x1={x}
                          x2={x}
                          y1={CHART_TOP + PLOT_HEIGHT}
                          y2={CHART_TOP + PLOT_HEIGHT + 4}
                        />
                        <text
                          className="curve-axis-label curve-x-label"
                          x={x}
                          y={CHART_TOP + PLOT_HEIGHT + 19}
                          textAnchor="middle"
                        >
                          {stripFrameExtension(frame.stem || frame.frame)}
                        </text>
                      </g>
                    );
                  })}
                  <line
                    className="curve-axis-line"
                    x1={CHART_LEFT}
                    x2={CHART_LEFT + PLOT_WIDTH}
                    y1={CHART_TOP + PLOT_HEIGHT}
                    y2={CHART_TOP + PLOT_HEIGHT}
                  />
                  <line
                    className="curve-axis-line"
                    x1={CHART_LEFT}
                    x2={CHART_LEFT}
                    y1={CHART_TOP}
                    y2={CHART_TOP + PLOT_HEIGHT}
                  />
                </g>

                {curves.map((seriesItem) =>
                  seriesItem.segments.map((segment, segmentIndex) => (
                    <path
                      key={`${seriesItem.vertebra}-segment-${segmentIndex}`}
                      className="curve-line"
                      d={buildSegmentPath(segment, xFor, yFor)}
                      fill="none"
                      stroke={seriesItem.color}
                      strokeWidth={1.6}
                      strokeLinecap="round"
                      strokeLinejoin="round"
                    />
                  )),
                )}

                {hoveredX !== null && hoveredY !== null ? (
                  <line
                    className="curve-hover-guide"
                    x1={hoveredX}
                    x2={hoveredX}
                    y1={CHART_TOP}
                    y2={CHART_TOP + PLOT_HEIGHT}
                    aria-hidden="true"
                  />
                ) : null}

                {curves.flatMap((seriesItem) =>
                  seriesItem.points.map((point) => {
                    const x = xFor(point.index);
                    const y = yFor(point.value);
                    const pointIssues = issueMap.get(pointKey(point.order, point.vertebra)) ?? [];
                    const draft = point.reviewState === 'draft';
                    const issueLabels = pointIssues.map((issue) => qcKindLabel(issue.kind));
                    const titleParts = [
                      point.frame,
                      point.vertebra,
                      formatMetricValue(point.value, metric),
                      reviewStateLabel(point.reviewState),
                    ];
                    if (pointIssues.length > 0) {
                      titleParts.push(`疑点：${issueLabels.join('、')}`);
                    }
                    const ariaLabel = formatCurvePointAriaLabel(point, metric, issueLabels);
                    return (
                      <g
                        key={`${point.order}-${point.vertebra}`}
                        className="curve-point-group"
                        role="button"
                        tabIndex={0}
                        aria-label={ariaLabel}
                        onClick={() => handlePointJump(point)}
                        onKeyDown={(event) => {
                          if (event.key === 'Enter' || event.key === ' ') {
                            event.preventDefault();
                            handlePointJump(point);
                          }
                        }}
                        onFocus={() => setHovered(point)}
                        onBlur={() =>
                          setHovered((current) => (current === point ? null : current))
                        }
                        onMouseEnter={() => setHovered(point)}
                        onMouseLeave={() =>
                          setHovered((current) => (current === point ? null : current))
                        }
                      >
                        <circle
                          className="curve-point-hit"
                          cx={x}
                          cy={y}
                          r={11}
                          aria-hidden="true"
                        />
                        <circle
                          className={`curve-point ${draft ? 'curve-point-draft' : 'curve-point-confirmed'}`}
                          cx={x}
                          cy={y}
                          r={draft ? 4.2 : 3.6}
                          fill={draft ? '#1c1c1e' : seriesItem.color}
                          stroke={seriesItem.color}
                          strokeWidth={draft ? 2 : 1}
                          strokeDasharray={draft ? '2.5 2' : undefined}
                          aria-hidden="true"
                        >
                          <title>{titleParts.join(' · ')}</title>
                        </circle>
                        {pointIssues.length > 0 ? (
                          <path
                            className="curve-qc-marker"
                            d={`M ${x} ${y - 6.5} L ${x + 6.5} ${y} L ${x} ${y + 6.5} L ${x - 6.5} ${y} Z`}
                            fill="rgba(255, 69, 58, 0.16)"
                            stroke="#ff453a"
                            strokeWidth={1.6}
                            aria-hidden="true"
                          >
                            <title>
                              {`质控疑点：${pointIssues
                                .map(
                                  (issue) =>
                                    `${qcKindLabel(issue.kind)} ${formatQcValue(issue)}`,
                                )
                                .join('；')}`}
                            </title>
                          </path>
                        ) : null}
                      </g>
                    );
                  }),
                )}
                {hoveredX !== null && hoveredY !== null ? (
                  <circle
                    className="curve-hover-ring"
                    cx={hoveredX}
                    cy={hoveredY}
                    r={8}
                    aria-hidden="true"
                  />
                ) : null}
              </svg>
            </div>
            <div
              className="curve-hover-info"
              aria-live="polite"
              title="悬停或聚焦数据点查看详情；点击跳转，聚焦后按 Enter / 空格跳转。"
            >
              {hovered
                ? `${hovered.frame} · ${hovered.vertebra} · ${formatMetricValue(
                    hovered.value,
                    metric,
                  )} · ${reviewStateLabel(hovered.reviewState)}${
                    (issueMap.get(pointKey(hovered.order, hovered.vertebra)) ?? []).length > 0
                      ? ` · 质控疑点：${(issueMap.get(pointKey(hovered.order, hovered.vertebra)) ?? [])
                          .map((issue) => qcKindLabel(issue.kind))
                          .join('、')}`
                      : ''
                  }`
                : '悬停或聚焦数据点查看详情'}
            </div>
          </div>

          <div className="curve-dashboard-lower">
            <section className="curve-summary-card" aria-label="曲线摘要">
              <h3 className="curve-section-title">摘要</h3>
              <div className="curve-stats">
                <div className="curve-stat">
                  <span className="curve-stat-label">测量帧</span>
                  <span className="curve-stat-value">
                    {measuredFrames} / {frames.length}
                  </span>
                </div>
                <div className="curve-stat">
                  <span className="curve-stat-label">质控疑点</span>
                  <span className="curve-stat-value">{issues.length}</span>
                </div>
              </div>
              <div className="curve-ranges">
                {ranges.length > 0 ? (
                  ranges.map((range) => (
                    <div className="curve-range-row" key={range.vertebra}>
                      <span className="curve-range-level">
                        <span
                          className="curve-legend-dot"
                          style={{ backgroundColor: range.color }}
                          aria-hidden="true"
                        />
                        {range.vertebra}
                      </span>
                      <span className="curve-range-values">
                        {formatMetricValue(range.min, metric)}
                        {range.max !== range.min
                          ? ` – ${formatMetricValue(range.max, metric)}`
                          : ''}
                        <span className="curve-range-count"> · {range.count} 点</span>
                      </span>
                    </div>
                  ))
                ) : (
                  <span className="muted-inline">暂无测量</span>
                )}
              </div>
            </section>

            <section className="curve-qc-section" aria-label="质控疑点列表">
              <h3 className="curve-section-title">
                质控疑点 <span className="curve-section-count">{issues.length}</span>
              </h3>
              {issues.length > 0 ? (
                <div className="curve-qc-list">
                  {issues.map((issue, index) => {
                    const detail = formatQcMessage(issue);
                    return (
                      <button
                        key={`${issue.series}-${issue.frame}-${issue.vertebra}-${issue.kind}-${index}`}
                        type="button"
                        className="curve-qc-item"
                        aria-label={`跳转到 ${issue.frame} ${issue.vertebra} ${qcKindLabel(issue.kind)}`}
                        title={detail === '—' ? undefined : detail}
                        onClick={() => handleIssueJump(issue)}
                      >
                        <span className="curve-qc-item-main">
                          <span className="curve-qc-frame">{issue.frame}</span>
                          {' · '}
                          <span className="curve-qc-level">{issue.vertebra}</span>
                          {' · '}
                          <span className="curve-qc-kind">{qcKindLabel(issue.kind)}</span>
                        </span>
                        <span className="curve-qc-value">{formatQcValue(issue)}</span>
                      </button>
                    );
                  })}
                </div>
              ) : (
                <div className="curve-qc-empty">当前序列无疑点</div>
              )}
            </section>
          </div>
        </>
      )}
    </Modal>
  );
}
