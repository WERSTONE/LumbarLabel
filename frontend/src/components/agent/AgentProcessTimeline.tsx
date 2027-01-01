import { Fragment, useEffect, useRef, useState } from 'react';
import { buildAgentPreviewUrl } from '../../api/client';
import type { AgentJobSnapshot, AgentToolEvent } from '../../api/types';
import {
  actionableEvents,
  agentActionKind,
  agentEventRound,
  agentStepTiming,
  describeAgentAction,
  formatMissingReason,
  readableAgentError,
  type AgentActionKind,
} from '../../lib/agentProcess';
import { Icon, type IconName } from '../Icons';
import { conflictLabel } from './agentPanelUtils';

const ACTION_KIND_META: Record<
  AgentActionKind,
  { label: string; icon: IconName }
> = {
  read: { label: '读取', icon: 'search' },
  render: { label: '渲染', icon: 'layers' },
  observe: { label: '观察', icon: 'eye' },
  locate: { label: '定位', icon: 'target' },
  candidate: { label: '候选', icon: 'sparkles' },
  fit: { label: '拟合', icon: 'fit' },
  adjust: { label: '调整', icon: 'edit' },
  save: { label: '保存', icon: 'save' },
  missing: { label: '缺失', icon: 'alert' },
  error: { label: '失败', icon: 'alert' },
  other: { label: '操作', icon: 'tag' },
};

function toolLabelFor(event: AgentToolEvent, title: string): string {
  return event.name && event.name !== title ? event.name : '';
}

function AgentStepThumb({
  src,
  alt,
}: {
  src: string;
  alt: string;
}) {
  const [state, setState] = useState<'loading' | 'loaded' | 'error'>('loading');
  useEffect(() => {
    setState('loading');
  }, [src]);
  if (state === 'error') {
    return (
      <span
        className="agent-process-thumb is-fallback"
        role="img"
        aria-label={`${alt}（不可用）`}
        title="预览不可用"
      >
        无预览
      </span>
    );
  }
  const loaded = state === 'loaded';
  return (
    <span
      className={`agent-process-thumb-slot${loaded ? ' is-loaded' : ' is-loading'}`}
    >
      {!loaded ? (
        <span
          className="agent-process-thumb-skeleton"
          role="img"
          aria-label={`${alt}（加载中）`}
        >
          <Icon name="eye" size={12} />
        </span>
      ) : null}
      <img
        className={`agent-process-thumb${loaded ? ' is-loaded' : ''}`}
        src={src}
        alt={alt}
        loading="lazy"
        decoding="async"
        onLoad={() => setState('loaded')}
        onError={() => setState('error')}
      />
    </span>
  );
}

interface AgentProcessTimelineProps {
  job: AgentJobSnapshot;
  running: boolean;
  showProcess: boolean;
  onToggleShowProcess?: (next: boolean) => void;
  followAgent: boolean;
  onToggleFollowAgent?: (next: boolean) => void;
  selectedStepSeq: number | null;
  onSelectStepSeq?: (seq: number | null) => void;
}

export function AgentProcessTimeline({
  job,
  running,
  showProcess,
  onToggleShowProcess,
  followAgent,
  onToggleFollowAgent,
  selectedStepSeq,
  onSelectStepSeq,
}: AgentProcessTimelineProps) {
  const listRef = useRef<HTMLOListElement>(null);
  const actionable = actionableEvents(job.events);
  const steps = actionable.length > 0 ? actionable : job.events;
  const stepCount = steps.length;
  const selectedIndex = (() => {
    if (selectedStepSeq == null) return stepCount - 1;
    const index = steps.findIndex((event) => event.seq === selectedStepSeq);
    return index >= 0 ? index : stepCount - 1;
  })();
  const liveMode = selectedStepSeq == null;
  const hasRunningEvent = steps.some((event) => event.status === 'running');
  const stepMeta = steps.map((event) => ({
    event,
    kind: agentActionKind(event),
    round: agentEventRound(event),
  }));
  const roundCounts = new Map<number, number>();
  stepMeta.forEach((item) => {
    if (item.round !== null) {
      roundCounts.set(item.round, (roundCounts.get(item.round) ?? 0) + 1);
    }
  });
  const roundStarts = new Set<number>();
  let previousRound: number | null = null;
  stepMeta.forEach((item, index) => {
    if (
      item.round !== null &&
      item.round !== previousRound &&
      (roundCounts.get(item.round) ?? 0) > 1
    ) {
      roundStarts.add(index);
    }
    if (item.round !== null) previousRound = item.round;
  });

  useEffect(() => {
    if (!showProcess) return;
    const list = listRef.current;
    if (!list) return;
    if (liveMode) {
      if (running) list.scrollTop = list.scrollHeight;
      return;
    }
    if (selectedStepSeq == null) return;
    const target = list.querySelector<HTMLElement>(
      `[data-step-seq="${selectedStepSeq}"]`,
    );
    if (target && typeof target.scrollIntoView === 'function') {
      try {
        target.scrollIntoView({ block: 'nearest' });
      } catch {
        // jsdom or older environments may not support options.
      }
    }
  }, [
    showProcess,
    liveMode,
    running,
    selectedStepSeq,
    stepCount,
    job.id,
    job.events,
  ]);

  const selectStep = (seq: number | null) => {
    onSelectStepSeq?.(seq);
  };
  const goPrev = () => {
    if (selectedIndex > 0) selectStep(steps[selectedIndex - 1].seq);
  };
  const goNext = () => {
    if (selectedIndex >= 0 && selectedIndex < stepCount - 1) {
      selectStep(steps[selectedIndex + 1].seq);
    }
  };
  const prevDisabled = !onSelectStepSeq || selectedIndex <= 0;
  const nextDisabled = !onSelectStepSeq || selectedIndex >= stepCount - 1;
  const liveDisabled = !onSelectStepSeq || liveMode;

  return (
    <section className="agent-process" aria-label="AI 操作过程">
      <div className="agent-process-head">
        <span className="agent-process-title">操作过程</span>
        <div className="agent-process-switches">
          <label className="agent-process-toggle">
            <input
              type="checkbox"
              checked={showProcess}
              onChange={(event) => onToggleShowProcess?.(event.target.checked)}
              disabled={!onToggleShowProcess}
            />
            <span>显示 AI 过程</span>
          </label>
          <label className="agent-process-toggle">
            <input
              type="checkbox"
              checked={followAgent}
              onChange={(event) => onToggleFollowAgent?.(event.target.checked)}
              disabled={!onToggleFollowAgent}
            />
            <span>跟随 AI</span>
          </label>
        </div>
      </div>
      {showProcess ? (
        <>
          <div className="agent-process-toolbar">
            <div className="agent-process-playback" role="group" aria-label="步骤回放">
              <button
                type="button"
                className="btn btn-xs"
                onClick={goPrev}
                disabled={prevDisabled}
                title="上一步"
              >
                上一步
              </button>
              <button
                type="button"
                className="btn btn-xs"
                onClick={goNext}
                disabled={nextDisabled}
                title="下一步"
              >
                下一步
              </button>
              <button
                type="button"
                className={`btn btn-xs${liveMode ? ' is-active' : ''}`}
                onClick={() => selectStep(null)}
                disabled={liveDisabled}
                aria-pressed={liveMode}
                title="回到实时最新"
              >
                实时
              </button>
            </div>
            <span className="agent-process-hint">
              {liveMode
                ? running
                  ? '实时跟随最新步骤'
                  : '显示最终状态'
                : `回放第 ${selectedIndex + 1}/${stepCount} 步`}
            </span>
          </div>
          <ol
            className="agent-steps agent-process-list"
            ref={listRef}
            aria-label="AI 操作步骤"
          >
            {stepMeta.map(({ event, kind, round }, index) => {
              const data = event.data;
              const title = describeAgentAction(event) || event.title;
              const conflict =
                typeof data?.conflict === 'string' && data.conflict.trim()
                  ? data.conflict.trim()
                  : null;
              const skippedCount = Array.isArray(data?.skipped)
                ? data.skipped.length
                : 0;
              const eventError =
                event.status === 'error' ||
                data?.status === 'error' ||
                Boolean(conflict);
              const reasonRaw =
                typeof data?.reason === 'string' && data.reason.trim()
                  ? data.reason.trim()
                  : null;
              const messageRaw =
                typeof data?.message === 'string' && data.message.trim()
                  ? data.message.trim()
                  : null;
              const dataDetailRaw =
                typeof data?.detail === 'string' && data.detail.trim()
                  ? data.detail.trim()
                  : null;
              const warningsRaw = Array.isArray(data?.warnings)
                ? data.warnings
                    .map((item) =>
                      typeof item === 'string' ? item.trim() : '',
                    )
                    .filter(Boolean)
                : [];
              const isLocate = kind === 'locate';
              const locateWarnings = isLocate
                ? Array.from(new Set(warningsRaw))
                : [];
              const detailParts: string[] = [];
              // Conflict rows show a concise Chinese label; errors/detail are
              // translated so raw English API wording stays out of the UI.
              if (!conflict) {
                const candidates: Array<string | null> = [];
                if (event.detail && event.detail !== title) {
                  candidates.push(
                    reasonRaw
                      ? event.detail.split(reasonRaw).join(formatMissingReason(reasonRaw))
                      : event.detail,
                  );
                }
                if (messageRaw && !title.includes(messageRaw)) {
                  candidates.push(
                    eventError ? readableAgentError(messageRaw) : messageRaw,
                  );
                }
                if (dataDetailRaw && !title.includes(dataDetailRaw)) {
                  candidates.push(dataDetailRaw);
                }
                if (reasonRaw) {
                  const reason = formatMissingReason(reasonRaw);
                  if (!title.includes(reason)) candidates.push(reason);
                }
                for (const warning of warningsRaw) {
                  if (!isLocate && !title.includes(warning)) {
                    candidates.push(warning);
                  }
                }
                for (const rawPart of candidates) {
                  if (!rawPart) continue;
                  const part = eventError
                    ? readableAgentError(rawPart)
                    : rawPart;
                  if (
                    part &&
                    !title.includes(part) &&
                    !detailParts.includes(part)
                  ) {
                    detailParts.push(part);
                  }
                }
              }
              if (skippedCount > 0) detailParts.push(`跳过 ${skippedCount} 项`);
              const detail = detailParts.join(' · ');
              const timing = agentStepTiming(data);
              const tooltipDetail = conflict
                ? conflictLabel(conflict)
                : [detail, ...(isLocate ? locateWarnings : [])]
                    .filter(Boolean)
                    .join(' · ');
              const rawTitle = [
                title,
                toolLabelFor(event, title),
                timing,
                tooltipDetail,
              ]
                .filter(Boolean)
                .join(' · ');
              const isError = eventError;
              // Only backend-reported conflicts get conflict styling; plain
              // tool/guardrail failures are shown as errors ("失败").
              const isConflictRow = Boolean(conflict);
              const isSelected = liveMode
                ? index === stepCount - 1
                : event.seq === selectedStepSeq;
              const previewVersion =
                typeof data?.preview_version === 'number' &&
                Number.isFinite(data.preview_version)
                  ? data.preview_version
                  : null;
              const toolLabel = toolLabelFor(event, title);
              const singleRound =
                round !== null && (roundCounts.get(round) ?? 0) <= 1;
              const kindMeta = ACTION_KIND_META[kind];
              const locateCandidates =
                kind === 'locate' && Array.isArray(data?.candidates)
                  ? data.candidates.filter(
                      (candidate): candidate is NonNullable<typeof candidate> =>
                        Boolean(candidate) && typeof candidate === 'object',
                    )
                  : [];
              return (
                <Fragment key={`${event.seq}-${index}`}>
                  {roundStarts.has(index) && round !== null ? (
                    <li
                      className="agent-round-header"
                      role="presentation"
                      data-round={round}
                    >
                      <span>第 {round} 轮</span>
                    </li>
                  ) : null}
                  <li
                    data-step-seq={event.seq}
                    className={`agent-step-row agent-process-step is-${event.status}${
                      isError ? ' is-error' : ''
                    }${isConflictRow ? ' is-conflict' : ''}${
                      isSelected ? ' is-active' : ''
                    } is-kind-${kind}`}
                  >
                    <button
                      type="button"
                      className={`agent-process-step-btn${
                        isSelected ? ' is-active' : ''
                      }`}
                      onClick={() => selectStep(event.seq)}
                      aria-current={isSelected ? 'step' : undefined}
                      title={`第 ${index + 1} 步：${rawTitle}`}
                    >
                      <span className="agent-step-index" aria-hidden="true">
                        {index + 1}
                      </span>
                      <span
                        className={`agent-step-icon is-kind-${kind}`}
                        aria-hidden="true"
                      >
                        {event.status === 'running' ? (
                          <span className="spinner spinner-sm" />
                        ) : (
                          <Icon name={kindMeta.icon} size={12} />
                        )}
                      </span>
                      <span className="agent-process-body">
                        <span className="agent-process-title-row">
                          <span className="agent-step-title" title={title}>
                            {title}
                          </span>
                          {isSelected ? (
                            <span className="agent-step-flag">
                              {liveMode ? '当前' : '回放'}
                            </span>
                          ) : null}
                        </span>
                        <span className="agent-step-meta-row">
                          <span
                            className={`agent-step-kind is-kind-${kind}`}
                          >
                            {kind === 'error' && conflict
                              ? '冲突'
                              : kindMeta.label}
                          </span>
                          {singleRound && round !== null ? (
                            <span
                              className="agent-step-round"
                              title={`模型第 ${round} 轮`}
                            >
                              R{round}
                            </span>
                          ) : null}
                          {toolLabel ? (
                            <span
                              className="agent-process-tool"
                              title={event.name}
                            >
                              {toolLabel}
                            </span>
                          ) : null}
                          {timing ? (
                            <span
                              className="agent-step-timing"
                              title={timing}
                            >
                              {timing}
                            </span>
                          ) : null}
                          {detail ? (
                            <span
                              className="agent-step-detail"
                              title={detail}
                            >
                              {detail}
                            </span>
                          ) : null}
                        </span>
                        {conflict ? (
                          <span className="agent-process-conflict">
                            {conflictLabel(conflict)}
                          </span>
                        ) : null}
                      </span>
                      {previewVersion !== null ? (
                        <AgentStepThumb
                          src={buildAgentPreviewUrl(
                            job.id,
                            previewVersion,
                          )}
                          alt={`步骤 ${event.seq} 预览`}
                        />
                      ) : null}
                    </button>
                    {locateCandidates.length > 0 ? (
                      <div
                        className="agent-locate-list"
                        aria-label="定位候选置信度"
                      >
                        {locateCandidates.map((candidate, candidateIndex) => {
                          const confidence =
                            typeof candidate.confidence === 'number' &&
                            Number.isFinite(candidate.confidence)
                              ? candidate.confidence
                              : null;
                          const scoreValue =
                            typeof candidate.score === 'number' &&
                            Number.isFinite(candidate.score)
                              ? candidate.score
                              : null;
                          let topIndex = -1;
                          let topValue = -Infinity;
                          locateCandidates.forEach((item, itemIndex) => {
                            const value =
                              typeof item.confidence === 'number' &&
                              Number.isFinite(item.confidence)
                                ? item.confidence
                                : typeof item.score === 'number' &&
                                    Number.isFinite(item.score)
                                  ? item.score
                                  : -Infinity;
                            if (value > topValue) {
                              topValue = value;
                              topIndex = itemIndex;
                            }
                          });
                          const isTop = candidateIndex === topIndex && topValue > 0;
                          const isLow =
                            confidence !== null && confidence < 0.5;
                          const confidencePct =
                            confidence !== null
                              ? Math.max(0, Math.min(1, confidence)) * 100
                              : null;
                          const titleParts = [
                            candidate.vertebra,
                            confidence !== null
                              ? `置信 ${(confidence * 100).toFixed(0)}%`
                              : '',
                            typeof candidate.angle_deg === 'number'
                              ? `角度 ${candidate.angle_deg.toFixed(1)}°`
                              : '',
                            typeof candidate.lam === 'number'
                              ? `λ ${candidate.lam.toFixed(2)}`
                              : '',
                            typeof candidate.score === 'number'
                              ? `score ${candidate.score.toFixed(2)}`
                              : '',
                            candidate.template_source ?? '',
                          ].filter(Boolean);
                          return (
                            <span
                              key={`${candidate.vertebra}-${candidate.cx}-${candidate.cy}`}
                              className={`agent-locate-item${
                                isTop ? ' is-top' : ''
                              }${isLow ? ' is-low' : ''}`}
                              title={titleParts.join(' · ')}
                            >
                              <b>{candidate.vertebra}</b>
                              <em>
                                {confidence !== null
                                  ? `${Math.round(confidence * 100)}%`
                                  : scoreValue !== null
                                    ? scoreValue.toFixed(2)
                                    : '—'}
                              </em>
                              {confidencePct !== null ? (
                                <span
                                  className="agent-locate-bar"
                                  aria-hidden="true"
                                >
                                  <span
                                    style={{
                                      width: `${Math.round(confidencePct)}%`,
                                    }}
                                  />
                                </span>
                              ) : null}
                            </span>
                          );
                        })}
                      </div>
                    ) : null}
                    {locateWarnings.length > 0 ? (
                      <div
                        className="agent-locate-warnings"
                        role="status"
                        title={locateWarnings.join('\n')}
                      >
                        {locateWarnings.map((warning, index) => (
                          <span
                            key={index}
                            className="agent-locate-warning"
                          >
                            <Icon name="alert" size={10} />
                            <span>{warning}</span>
                          </span>
                        ))}
                      </div>
                    ) : null}
                  </li>
                </Fragment>
              );
            })}
            {running && !hasRunningEvent ? (
              <li className="agent-step-row agent-process-step is-running is-static">
                <span className="agent-step-icon" aria-hidden="true">
                  <span className="spinner spinner-sm" />
                </span>
                <span className="agent-step-title">分析中</span>
              </li>
            ) : null}
          </ol>
        </>
      ) : null}
    </section>
  );
}
