import { useEffect, useMemo, useRef, useState } from 'react';
import { buildImageUrl } from '../api/client';
import type { BranchInfo, BranchRecord, ContextResponse, FrameInfo, FrameStatus } from '../api/types';
import {
  branchColor,
  branchLabel,
  FRAME_STATUS_COLORS,
  FRAME_STATUS_LABELS,
} from '../state';
import { Icon } from './Icons';

const CELL_WIDTH = 66;
const CELL_GAP = 8;
const STEP = CELL_WIDTH + CELL_GAP;

interface FilmstripProps {
  subject: string;
  series: string;
  frames: FrameInfo[];
  currentFrame: string | null;
  context: ContextResponse | null;
  branches?: BranchRecord[];
  activeRepeat?: string | null;
  collapsed?: boolean;
  onToggleCollapsed?: () => void;
  onSelectFrame: (name: string) => void;
  onManageBranches?: () => void;
}

interface BranchSpan extends BranchInfo {
  color: string;
  label: string;
  startIndex: number;
  endIndex: number;
}

function LazyThumb({
  subject,
  series,
  frame,
  index,
  active,
  status,
  branchColors,
  activeRepeat,
  onSelect,
}: {
  subject: string;
  series: string;
  frame: FrameInfo;
  index: number;
  active: boolean;
  status: FrameStatus;
  branchColors: string[];
  activeRepeat?: string | null;
  onSelect: (name: string) => void;
}) {
  const buttonRef = useRef<HTMLButtonElement>(null);
  const [visible, setVisible] = useState(false);
  const [loaded, setLoaded] = useState(false);
  const [failed, setFailed] = useState(false);

  useEffect(() => {
    const element = buttonRef.current;
    if (!element) return;
    if (typeof IntersectionObserver === 'undefined') {
      setVisible(true);
      return;
    }
    const observer = new IntersectionObserver(
      (entries) => {
        if (entries.some((entry) => entry.isIntersecting)) {
          setVisible(true);
          observer.disconnect();
        }
      },
      { rootMargin: '240px' },
    );
    observer.observe(element);
    return () => observer.disconnect();
  }, []);

  return (
    <button
      ref={buttonRef}
      type="button"
      className={`film-cell ${active ? 'is-active' : ''}`}
      style={{ width: CELL_WIDTH }}
      title={`${frame.name} · ${FRAME_STATUS_LABELS[status]}${
        (frame.ai_drafts ?? 0) > 0 ? ` · ${frame.ai_drafts} 条 AI 草稿` : ''
      }`}
      aria-current={active ? 'true' : undefined}
      aria-label={`第 ${index + 1} 帧 ${frame.name} · ${FRAME_STATUS_LABELS[status]}${
        (frame.ai_drafts ?? 0) > 0 ? ` · ${frame.ai_drafts} 条 AI 草稿` : ''
      }`}
      onClick={() => onSelect(frame.name)}
    >
      <span className="film-thumb">
        {visible ? (
          <img
            src={buildImageUrl({
              subject,
              series,
              frame: frame.name,
              mode: 'display',
              repeat: activeRepeat ?? undefined,
            })}
            alt=""
            loading="lazy"
            decoding="async"
            draggable={false}
            className={loaded ? 'is-loaded' : ''}
            onLoad={() => setLoaded(true)}
            onError={() => setFailed(true)}
          />
        ) : null}
        {!loaded && !failed ? <span className="film-placeholder" aria-hidden="true" /> : null}
        {failed ? (
          <span className="film-failed" aria-hidden="true">
            <Icon name="alert" size={14} />
          </span>
        ) : null}
        <span
          className="status-dot film-dot"
          style={{ backgroundColor: FRAME_STATUS_COLORS[status] }}
          aria-hidden="true"
        />
        {(frame.ai_drafts ?? 0) > 0 ? (
          <span className="ai-tag film-ai-tag" aria-hidden="true">
            AI
          </span>
        ) : null}
        {branchColors.length > 0 ? (
          <span className="film-cell-branches" aria-hidden="true">
            {branchColors.map((color, stripeIndex) => (
              <i key={stripeIndex} style={{ backgroundColor: color }} />
            ))}
          </span>
        ) : null}
      </span>
      <span className="film-caption">{frame.stem || frame.name}</span>
    </button>
  );
}

export function Filmstrip({
  subject,
  series,
  frames,
  currentFrame,
  context,
  branches: branchesProp,
  activeRepeat,
  collapsed = false,
  onToggleCollapsed,
  onSelectFrame,
  onManageBranches,
}: FilmstripProps) {
  const scrollRef = useRef<HTMLDivElement>(null);
  const branches: BranchInfo[] = useMemo(() => {
    if (branchesProp) return branchesProp;
    const list = context?.branches ?? context?.series_meta?.branches ?? [];
    return Array.isArray(list) ? list : [];
  }, [branchesProp, context]);

  const frameIndex = useMemo(() => {
    const map = new Map<string, number>();
    frames.forEach((frame, index) => {
      map.set(frame.name, index);
      map.set(frame.stem, index);
    });
    return map;
  }, [frames]);

  const branchSpans = useMemo<BranchSpan[]>(() => {
    const spans: BranchSpan[] = [];
    for (const branch of branches) {
      const startIndex = branch.start ? frameIndex.get(branch.start) : undefined;
      const endIndex = branch.end ? frameIndex.get(branch.end) : undefined;
      if (startIndex === undefined || endIndex === undefined) continue;
      const low = Math.min(startIndex, endIndex);
      const high = Math.max(startIndex, endIndex);
      spans.push({
        ...branch,
        label: branchLabel(branch),
        color: branchColor(branch),
        startIndex: low,
        endIndex: high,
      });
    }
    return spans;
  }, [branches, frameIndex]);

  const currentIndex = currentFrame
    ? frames.findIndex((frame) => frame.name === currentFrame)
    : -1;

  useEffect(() => {
    const container = scrollRef.current;
    if (!container || !currentFrame) return;
    const cell = container.querySelector<HTMLElement>(
      `[data-frame="${CSS.escape(currentFrame)}"]`,
    );
    if (!cell) return;
    const containerRect = container.getBoundingClientRect();
    const cellRect = cell.getBoundingClientRect();
    if (
      cellRect.left < containerRect.left + 8 ||
      cellRect.right > containerRect.right - 8
    ) {
      const delta =
        cellRect.left -
        containerRect.left -
        (containerRect.width - cellRect.width) / 2;
      const reduce =
        typeof window.matchMedia === 'function' &&
        window.matchMedia('(prefers-reduced-motion: reduce)').matches;
      if (typeof container.scrollBy === 'function') {
        container.scrollBy({ left: delta, behavior: reduce ? 'auto' : 'smooth' });
      } else {
        container.scrollLeft += delta;
      }
    }
  }, [currentFrame, frames]);

  if (frames.length === 0) return null;

  const confirmed = frames.filter((frame) => frame.status === 'confirmed').length;
  const progress = frames.length > 0 ? confirmed / frames.length : 0;
  const currentBranches = branchSpans.filter(
    (span) => currentIndex >= span.startIndex && currentIndex <= span.endIndex,
  );
  const trackWidth = frames.length * STEP - CELL_GAP;
  const lanes = Math.min(branchSpans.length, 4);

  return (
    <section
      className={`filmstrip ${collapsed ? 'is-collapsed' : ''}`}
      aria-label="帧胶片"
    >
      <div className="film-header">
        <span className="section-label">帧序列</span>
        <span className="film-series" title={series}>
          {series}
        </span>
        {currentBranches.length > 0 ? (
          <span className="film-current-branch">
            当前：{currentBranches.map((span) => span.label).join(' / ')}
          </span>
        ) : null}
        {branchSpans.length > 0 ? (
          <div className="film-branch-chips" aria-label="动作分支">
            {branchSpans.map((span, index) => (
              <button
                key={`${span.label}-${index}`}
                type="button"
                className="branch-chip"
                title={`${span.label}：${frames[span.startIndex]?.name ?? ''} → ${
                  frames[span.endIndex]?.name ?? ''
                }`}
                onClick={() => {
                  const target = frames[span.startIndex];
                  if (target) onSelectFrame(target.name);
                }}
              >
                <span
                  className="branch-dot"
                  style={{ backgroundColor: span.color }}
                  aria-hidden="true"
                />
                {span.label}
              </button>
            ))}
          </div>
        ) : null}
        <span className="film-spacer" />
        {onManageBranches ? (
          <button
            type="button"
            className="film-manage-btn"
            title="管理动作分支"
            aria-label="管理动作分支"
            onClick={onManageBranches}
          >
            <Icon name="branch" size={13} />
            <span>分支</span>
          </button>
        ) : null}
        {onToggleCollapsed ? (
          <button
            type="button"
            className="film-collapse-btn"
            aria-expanded={!collapsed}
            aria-label={collapsed ? '展开帧胶片' : '收起帧胶片'}
            title={collapsed ? '展开帧胶片' : '收起帧胶片（给画布更多空间）'}
            onClick={onToggleCollapsed}
          >
            <Icon name="chevronDown" size={13} />
          </button>
        ) : null}
        <span
          className="film-count"
          title={`已确认 ${confirmed} / ${frames.length}`}
        >
          已确认 {confirmed}/{frames.length}
        </span>
        <span
          className="film-progress"
          role="progressbar"
          aria-label="已确认帧进度"
          aria-valuemin={0}
          aria-valuemax={frames.length}
          aria-valuenow={confirmed}
          title={`已确认 ${confirmed} / ${frames.length}`}
        >
          <span style={{ width: `${Math.round(progress * 100)}%` }} />
        </span>
      </div>

      {collapsed ? null : (
      <div className="film-scroll" ref={scrollRef}>
        <div className="film-track" style={{ width: trackWidth }}>
          <div className="film-cells">
            {frames.map((frame, index) => {
              const status = frame.status ?? 'none';
              const colors = branchSpans
                .filter((span) => index >= span.startIndex && index <= span.endIndex)
                .map((span) => span.color);
              return (
                <div
                  key={frame.name}
                  className="film-cell-wrap"
                  data-frame={frame.name}
                  style={{ width: CELL_WIDTH }}
                >
                  <LazyThumb
                    subject={subject}
                    series={series}
                    frame={frame}
                    index={index}
                    active={frame.name === currentFrame}
                    status={status}
                    branchColors={colors}
                    activeRepeat={activeRepeat}
                    onSelect={onSelectFrame}
                  />
                </div>
              );
            })}
          </div>
          {branchSpans.length > 0 ? (
            <div
              className="film-branch-track"
              style={{ height: lanes * 5 + 4 }}
              aria-label="分支轨道"
            >
              {branchSpans.map((span, index) => (
                <button
                  key={`${span.label}-bar-${index}`}
                  type="button"
                  className="branch-bar"
                  style={{
                    left: span.startIndex * STEP,
                    width: (span.endIndex - span.startIndex) * STEP + CELL_WIDTH,
                    top: Math.min(index, lanes - 1) * 5,
                    backgroundColor: span.color,
                  }}
                  title={`${span.label}（点击跳到起点）`}
                  aria-label={`${span.label}，跳到起点`}
                  onClick={() => {
                    const target = frames[span.startIndex];
                    if (target) onSelectFrame(target.name);
                  }}
                />
              ))}
            </div>
          ) : null}
        </div>
      </div>
      )}
    </section>
  );
}
