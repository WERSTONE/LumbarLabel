import { useEffect, useMemo, useRef, useState } from 'react';
import { buildThumbnailUrl } from '../api/client';
import type { BranchInfo, BranchRecord, ContextResponse, FrameInfo, FrameStatus } from '../api/types';
import {
  computeFilmstripPrefetchIndices,
  computeFilmstripScrollTarget,
  computeFilmstripWindow,
  FILM_CELL_GAP,
  FILM_CELL_WIDTH,
  FILM_CELLS_HEIGHT,
  FILM_STEP,
  FILM_THUMBNAIL_MAX_SIZE,
  isFarFilmstripJump,
} from '../lib/filmstripVirtual';
import {
  branchColor,
  branchLabel,
  FRAME_STATUS_COLORS,
  FRAME_STATUS_LABELS,
} from '../state';
import { Icon } from './Icons';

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
  const src = buildThumbnailUrl(
    {
      subject,
      series,
      frame: frame.name,
      mode: 'display',
      repeat: activeRepeat ?? undefined,
    },
    FILM_THUMBNAIL_MAX_SIZE,
  );
  const [loadedSrc, setLoadedSrc] = useState<string | null>(null);
  const [failedSrc, setFailedSrc] = useState<string | null>(null);
  const loaded = loadedSrc === src;
  const failed = !loaded && failedSrc === src;

  return (
    <button
      type="button"
      className={`film-cell ${active ? 'is-active' : ''}`}
      style={{ width: FILM_CELL_WIDTH }}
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
        <img
          src={src}
          alt=""
          loading={active ? 'eager' : 'lazy'}
          fetchPriority={active ? 'high' : 'auto'}
          decoding="async"
          draggable={false}
          className={loaded ? 'is-loaded' : ''}
          onLoad={() => setLoadedSrc(src)}
          onError={() => setFailedSrc(src)}
        />
        {!loaded && !failed ? <span className="film-placeholder" aria-hidden="true" /> : null}
        {failed ? (
          <span className="film-failed" aria-hidden="true" title="缩略图不可用">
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
  onSelectFrame,
  onManageBranches,
}: FilmstripProps) {
  const sectionRef = useRef<HTMLElement>(null);
  const scrollRef = useRef<HTMLDivElement>(null);
  const [viewportWidth, setViewportWidth] = useState(0);
  const [scrollLeft, setScrollLeft] = useState(0);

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

  const prefetchedRef = useRef<{ scope: string; keys: Set<string> }>({
    scope: '',
    keys: new Set(),
  });

  // Warm only the immediate neighbours of the current frame. Active thumbnails
  // stay eager/high priority; this keeps rapid stepping responsive without
  // pulling the whole strip.
  useEffect(() => {
    if (collapsed || !subject || !series) return;
    const scope = `${subject}\u0000${series}\u0000${activeRepeat ?? ''}`;
    if (prefetchedRef.current.scope !== scope) {
      prefetchedRef.current = { scope, keys: new Set() };
    }
    if (currentIndex < 0) return;
    const indices = computeFilmstripPrefetchIndices({
      currentIndex,
      frameCount: frames.length,
      radius: 2,
    });
    for (const index of indices) {
      const neighbor = frames[index];
      if (!neighbor) continue;
      if (prefetchedRef.current.keys.has(neighbor.name)) continue;
      prefetchedRef.current.keys.add(neighbor.name);
      if (typeof Image === 'undefined') continue;
      const prefetch = new Image();
      prefetch.decoding = 'async';
      prefetch.src = buildThumbnailUrl(
        {
          subject,
          series,
          frame: neighbor.name,
          mode: 'display',
          repeat: activeRepeat ?? undefined,
        },
        FILM_THUMBNAIL_MAX_SIZE,
      );
    }
  }, [collapsed, subject, series, activeRepeat, currentIndex, frames]);

  // Measure the scroll viewport. Fall back to window resize events when
  // ResizeObserver is unavailable (older browsers / jsdom).
  useEffect(() => {
    if (collapsed) return;
    const container = scrollRef.current;
    if (!container) return;
    const measure = () => {
      const width = container.clientWidth;
      if (width > 0) {
        setViewportWidth((previous) => (previous === width ? previous : width));
      }
      const nextScroll = container.scrollLeft;
      setScrollLeft((previous) => (previous === nextScroll ? previous : nextScroll));
    };
    measure();
    let observer: ResizeObserver | null = null;
    if (typeof ResizeObserver !== 'undefined') {
      observer = new ResizeObserver(() => measure());
      observer.observe(container);
    } else {
      window.addEventListener('resize', measure);
    }
    return () => {
      if (observer) observer.disconnect();
      else window.removeEventListener('resize', measure);
    };
  }, [collapsed]);

  // Map vertical wheel (and trackpad horizontal swipe) onto the strip's
  // horizontal scroll without touching its virtualization or positioning.
  useEffect(() => {
    if (collapsed || frames.length === 0) return;
    const section = sectionRef.current;
    if (!section) return;
    const handleWheel = (event: WheelEvent) => {
      if (event.ctrlKey) return;
      const container = scrollRef.current;
      if (!container || container.scrollWidth <= container.clientWidth) return;
      const absX = Math.abs(event.deltaX);
      const absY = Math.abs(event.deltaY);
      if (absX === 0 && absY === 0) return;
      const unit =
        event.deltaMode === 1
          ? 16
          : event.deltaMode === 2
            ? container.clientWidth
            : 1;
      const rawDelta = absX > absY ? event.deltaX : event.deltaY;
      const delta = rawDelta * unit;
      event.preventDefault();
      const maxScroll = Math.max(0, container.scrollWidth - container.clientWidth);
      const next = Math.min(maxScroll, Math.max(0, container.scrollLeft + delta));
      if (next === container.scrollLeft) return;
      container.scrollLeft = next;
      setScrollLeft(next);
    };
    section.addEventListener('wheel', handleWheel, { passive: false });
    return () => section.removeEventListener('wheel', handleWheel);
  }, [collapsed, frames.length]);

  // Keep the current frame in view. Compute the target position from the
  // frame index so it works even when that cell is not currently mounted.
  useEffect(() => {
    if (collapsed) return;
    const container = scrollRef.current;
    if (!container || !currentFrame) return;
    const index = frameIndex.get(currentFrame);
    if (index === undefined) return;
    const measured = container.clientWidth;
    const viewport = measured > 0 ? measured : viewportWidth;
    const { shouldScroll, target } = computeFilmstripScrollTarget({
      index,
      frameCount: frames.length,
      scrollLeft: container.scrollLeft,
      viewportWidth: viewport,
    });
    if (shouldScroll) {
      const reduce =
        typeof window.matchMedia === 'function' &&
        window.matchMedia('(prefers-reduced-motion: reduce)').matches;
      const instant =
        reduce ||
        isFarFilmstripJump(target - container.scrollLeft, viewport);
      if (instant) {
        if (typeof container.scrollTo === 'function') {
          container.scrollTo({ left: target, behavior: 'auto' });
        }
        container.scrollLeft = target;
        setScrollLeft(target);
      } else if (typeof container.scrollTo === 'function') {
        // Let scroll events drive the virtual window during smooth scrolling so
        // the rendered slice stays aligned with the visible viewport.
        container.scrollTo({ left: target, behavior: 'smooth' });
      } else {
        container.scrollLeft = target;
        setScrollLeft(target);
      }
    }
  }, [currentFrame, frames, frameIndex, collapsed, viewportWidth]);

  if (frames.length === 0) return null;

  const confirmed = frames.filter((frame) => frame.status === 'confirmed').length;
  const progress = frames.length > 0 ? confirmed / frames.length : 0;
  const currentBranches = branchSpans.filter(
    (span) => currentIndex >= span.startIndex && currentIndex <= span.endIndex,
  );
  const trackWidth = frames.length * FILM_STEP - FILM_CELL_GAP;
  const lanes = Math.min(branchSpans.length, 4);

  const { firstIndex, lastIndex } = computeFilmstripWindow({
    frameCount: frames.length,
    scrollLeft,
    viewportWidth,
  });
  const visibleFrames: Array<{ frame: FrameInfo; index: number }> = [];
  for (let index = firstIndex; index <= lastIndex; index += 1) {
    const frame = frames[index];
    if (frame) visibleFrames.push({ frame, index });
  }

  const handleScroll = () => {
    const container = scrollRef.current;
    if (!container) return;
    setScrollLeft(container.scrollLeft);
    const width = container.clientWidth;
    if (width > 0) {
      setViewportWidth((previous) => (previous === width ? previous : width));
    }
  };

  return (
    <section
      ref={sectionRef}
      className={`filmstrip ${collapsed ? 'is-collapsed' : ''}`}
      aria-label="帧序列"
    >
      <div className="film-header">
        <span className="section-label">帧序列</span>
        <span className="film-series" title={series}>
          {series}
        </span>
        {currentBranches.length > 0 ? (
          <span
            className="film-current-branch"
            title={`当前分支：${currentBranches.map((span) => span.label).join(' / ')}`}
          >
            {currentBranches.map((span) => span.label).join(' / ')}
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
      <div className="film-scroll" ref={scrollRef} onScroll={handleScroll}>
        <div className="film-track" style={{ width: trackWidth }}>
          <div className="film-cells" style={{ height: FILM_CELLS_HEIGHT }}>
            {visibleFrames.map(({ frame, index }) => {
              const status = frame.status ?? 'none';
              const colors = branchSpans
                .filter((span) => index >= span.startIndex && index <= span.endIndex)
                .map((span) => span.color);
              return (
                <div
                  key={frame.name}
                  className="film-cell-wrap"
                  data-frame={frame.name}
                  style={{ width: FILM_CELL_WIDTH, left: index * FILM_STEP }}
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
                    left: span.startIndex * FILM_STEP,
                    width: (span.endIndex - span.startIndex) * FILM_STEP + FILM_CELL_WIDTH,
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
