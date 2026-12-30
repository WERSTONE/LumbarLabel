import {
  forwardRef,
  useEffect,
  useImperativeHandle,
  useMemo,
  useRef,
  useState,
  type KeyboardEvent,
} from 'react';
import type { FrameInfo, SeriesInfo, SubjectSummary } from '../api/types';
import {
  filterFrames,
  FRAME_STATUS_COLORS,
  FRAME_STATUS_LABELS,
} from '../state';
import { Dropdown } from './Dropdown';
import { Icon } from './Icons';

const FRAME_ROW_HEIGHT = 30;
const OVERSCAN = 6;

export interface SidebarHandle {
  focusSearch: () => void;
}

interface SidebarProps {
  subjects: SubjectSummary[];
  subject: string | null;
  onSelectSubject: (name: string) => void;
  seriesList: SeriesInfo[];
  series: string | null;
  onSelectSeries: (name: string) => void;
  frames: FrameInfo[];
  currentFrame: string | null;
  onSelectFrame: (name: string) => void;
  loadingSubjects: boolean;
  loadingFrames: boolean;
  framesError: string | null;
  onRetryFrames: () => void;
}

function kindLabel(kind: string | undefined, name?: string): string {
  const value = (kind ?? name ?? '').toLowerCase();
  if (value.includes('high')) return '高剂量';
  if (value.includes('low')) return '低剂量';
  return kind || '';
}

export const Sidebar = forwardRef<SidebarHandle, SidebarProps>(function Sidebar(
  {
    subjects,
    subject,
    onSelectSubject,
    seriesList,
    series,
    onSelectSeries,
    frames,
    currentFrame,
    onSelectFrame,
    loadingSubjects,
    loadingFrames,
    framesError,
    onRetryFrames,
  },
  ref,
) {
  const [query, setQuery] = useState('');
  const [onlyIncomplete, setOnlyIncomplete] = useState(false);
  const [onlyAiDrafts, setOnlyAiDrafts] = useState(false);
  const [scrollTop, setScrollTop] = useState(0);
  const [viewportHeight, setViewportHeight] = useState(360);
  const scrollRef = useRef<HTMLDivElement>(null);
  const searchRef = useRef<HTMLInputElement>(null);
  const lastScrolledKey = useRef('');

  useImperativeHandle(ref, () => ({
    focusSearch: () => {
      searchRef.current?.focus();
      searchRef.current?.select();
    },
  }));

  const subjectInfo = subjects.find((item) => item.name === subject) ?? null;
  const aiFrames = useMemo(
    () => frames.filter((frame) => (frame.ai_drafts ?? 0) > 0).length,
    [frames],
  );
  const filtered = useMemo(
    () => filterFrames(frames, query, onlyIncomplete, onlyAiDrafts),
    [frames, query, onlyIncomplete, onlyAiDrafts],
  );
  const frameNumbers = useMemo(() => {
    const map = new Map<string, number>();
    frames.forEach((frame, index) => map.set(frame.name, index));
    return map;
  }, [frames]);

  useEffect(() => {
    const element = scrollRef.current;
    if (!element) return;
    const measure = () => {
      setViewportHeight(element.clientHeight || 360);
    };
    measure();
    if (typeof ResizeObserver === 'undefined') return;
    const observer = new ResizeObserver(measure);
    observer.observe(element);
    return () => observer.disconnect();
  }, []);

  useEffect(() => {
    setScrollTop(0);
    if (scrollRef.current) scrollRef.current.scrollTop = 0;
  }, [query, onlyIncomplete, onlyAiDrafts, subject, series]);

  // Search/filter state is frame-list scoped; reset when object or series changes.
  useEffect(() => {
    setQuery('');
    setOnlyIncomplete(false);
    setOnlyAiDrafts(false);
  }, [subject, series]);

  useEffect(() => {
    const element = scrollRef.current;
    if (!element || !currentFrame) return;
    const index = filtered.findIndex((frame) => frame.name === currentFrame);
    if (index < 0) return;
    const key = `${subject}|${series}|${currentFrame}|${filtered.length}`;
    if (lastScrolledKey.current === key) return;
    lastScrolledKey.current = key;
    const top = index * FRAME_ROW_HEIGHT;
    const height = element.clientHeight || viewportHeight;
    if (top < element.scrollTop || top + FRAME_ROW_HEIGHT > element.scrollTop + height) {
      const target = Math.max(0, top - height / 2 + FRAME_ROW_HEIGHT / 2);
      const reduce =
        typeof window.matchMedia === 'function' &&
        window.matchMedia('(prefers-reduced-motion: reduce)').matches;
      if (typeof element.scrollTo === 'function') {
        element.scrollTo({ top: target, behavior: reduce ? 'auto' : 'smooth' });
      } else {
        element.scrollTop = target;
      }
    }
  }, [currentFrame, filtered, subject, series, viewportHeight]);

  const start = Math.max(0, Math.floor(scrollTop / FRAME_ROW_HEIGHT) - OVERSCAN);
  const end = Math.min(
    filtered.length,
    Math.ceil((scrollTop + viewportHeight) / FRAME_ROW_HEIGHT) + OVERSCAN,
  );
  const visible = filtered.slice(start, end);

  const handleSearchKeyDown = (event: KeyboardEvent<HTMLInputElement>) => {
    if (event.key === 'Escape') {
      event.preventDefault();
      if (query) setQuery('');
      else searchRef.current?.blur();
    }
  };

  const handleSelectFrame = (name: string) => {
    setQuery('');
    onSelectFrame(name);
  };

  const confirmedCount = frames.filter((frame) => frame.status === 'confirmed').length;

  const subjectsLoading = loadingSubjects && subjects.length === 0;
  const seriesLoading = loadingSubjects && seriesList.length === 0;
  const framesLoading = loadingFrames && frames.length === 0;

  return (
    <aside
      className="sidebar"
      aria-label="对象与帧导航"
      aria-busy={subjectsLoading || seriesLoading || framesLoading || undefined}
    >
      <div className="sidebar-section">
        <div className="section-head">
          <span className="section-label">对象</span>
          <span className="section-meta">
            {loadingSubjects ? '…' : `${subjects.length} 个对象`}
          </span>
        </div>
        {subjectsLoading ? (
          <div
            className="skeleton-list skeleton-subject"
            role="status"
            aria-label="正在载入对象"
            aria-busy="true"
          >
            <span className="skeleton-row skeleton-row-field" aria-hidden="true" />
          </div>
        ) : subjects.length === 0 ? (
          <div className="list-empty list-empty-compact">暂无对象</div>
        ) : (
          <Dropdown
            value={subject ?? ''}
            options={subjects.map((item) => ({
              value: item.name,
              label: `${item.name} · ${item.total_images} 帧`,
            }))}
            onChange={onSelectSubject}
            ariaLabel="选择对象"
            placeholder="未选择对象"
            title={subjectInfo?.path}
            className="subject-select"
            disabled={subjects.length === 0}
          />
        )}
      </div>

      <div className="sidebar-section series-section">
        <div className="section-head">
          <span className="section-label">序列</span>
          <span className="section-meta">{seriesList.length}</span>
        </div>
        <div className="series-list" role="group" aria-label="序列列表">
          {seriesLoading ? (
            <div
              className="skeleton-list skeleton-series"
              role="status"
              aria-label="正在载入序列"
              aria-busy="true"
            >
              {Array.from({ length: 3 }, (_, index) => (
                <span
                  key={index}
                  className="skeleton-row skeleton-row-series"
                  aria-hidden="true"
                />
              ))}
            </div>
          ) : seriesList.length === 0 ? (
            <div className="list-empty list-empty-compact">暂无序列</div>
          ) : (
            seriesList.map((item) => {
              const active = item.name === series;
              const label = kindLabel(item.kind, item.name);
              return (
                <button
                  key={item.name}
                  type="button"
                  className={`series-row ${active ? 'is-active' : ''}`}
                  aria-pressed={active}
                  aria-label={`${item.name}${label ? ` · ${label}` : ''} · ${item.count} 帧`}
                  title={`${item.name}${label ? ` · ${label}` : ''} · ${item.count} 帧`}
                  onClick={() => onSelectSeries(item.name)}
                >
                  <span
                    className={`series-dot kind-${(item.kind ?? '').toLowerCase()}`}
                    aria-hidden="true"
                  />
                  <span className="series-name">{item.name}</span>
                  <span className="series-count">{item.count}</span>
                </button>
              );
            })
          )}
        </div>
      </div>

      <div className="sidebar-section frames-section">
        <div className="section-head">
          <span className="section-label">帧</span>
          <span className="section-meta" title={`已确认 ${confirmedCount} / ${frames.length}`}>
            {framesLoading
              ? '…'
              : filtered.length === frames.length
                ? `已确认 ${confirmedCount}/${frames.length}`
                : `${filtered.length}/${frames.length} 帧`}
          </span>
        </div>
        <div className="search-row">
          <div className="search-field">
            <Icon name="search" size={14} />
            <input
              ref={searchRef}
              type="text"
              value={query}
              placeholder="搜索帧"
              aria-label="搜索帧号或文件名"
              spellCheck={false}
              onChange={(event) => setQuery(event.target.value)}
              onKeyDown={handleSearchKeyDown}
            />
            {query ? (
              <button
                type="button"
                className="search-clear"
                aria-label="清除搜索"
                onClick={() => {
                  setQuery('');
                  searchRef.current?.focus();
                }}
              >
                <Icon name="x" size={12} />
              </button>
            ) : null}
          </div>
          <div className="filter-segmented" role="group" aria-label="帧筛选">
            <button
              type="button"
              className={`filter-toggle ${onlyIncomplete ? 'is-active' : ''}`}
              aria-pressed={onlyIncomplete}
              title="只显示未完成帧（隐藏已确认）"
              onClick={() => setOnlyIncomplete((value) => !value)}
            >
              未完成
            </button>
            <button
              type="button"
              className={`filter-toggle filter-ai ${onlyAiDrafts ? 'is-active' : ''}`}
              aria-pressed={onlyAiDrafts}
              title={`只显示含未确认 AI 草稿的帧（${aiFrames}）`}
              aria-label={`只显示含未确认 AI 草稿的帧（${aiFrames} 帧）`}
              onClick={() => setOnlyAiDrafts((value) => !value)}
            >
              AI
            </button>
          </div>
        </div>

        <div
          ref={scrollRef}
          className="frame-list"
          role="region"
          aria-label="帧列表"
          aria-busy={framesLoading || undefined}
          onScroll={(event) => setScrollTop(event.currentTarget.scrollTop)}
        >
          {framesError ? (
            <div className="list-error" role="alert">
              <span>{framesError}</span>
              <button type="button" className="btn btn-sm" onClick={onRetryFrames}>
                重试
              </button>
            </div>
          ) : framesLoading ? (
            <div
              className="skeleton-list frame-skeleton"
              role="status"
              aria-label="正在载入帧"
              aria-busy="true"
            >
              {Array.from({ length: 8 }, (_, index) => (
                <div key={index} className="skeleton-frame-row" aria-hidden="true">
                  <span className="skeleton-block skeleton-index" />
                  <span className="skeleton-block skeleton-dot" />
                  <span
                    className="skeleton-block skeleton-name"
                    style={{ width: `${58 + ((index * 13) % 28)}%` }}
                  />
                </div>
              ))}
            </div>
          ) : filtered.length === 0 ? (
            <div className="list-empty list-empty-compact">
              {frames.length === 0
                ? '暂无帧'
                : onlyAiDrafts
                  ? '无 AI 草稿帧'
                  : onlyIncomplete
                    ? '无未完成帧'
                    : '无匹配帧'}
            </div>
          ) : (
            <div
              className="frame-list-virtual"
              style={{ height: filtered.length * FRAME_ROW_HEIGHT }}
            >
              <div
                className="frame-list-window"
                style={{ transform: `translateY(${start * FRAME_ROW_HEIGHT}px)` }}
              >
                {visible.map((frame) => {
                  const active = frame.name === currentFrame;
                  const status = frame.status ?? 'none';
                  const number = frameNumbers.get(frame.name);
                  return (
                    <button
                      key={frame.name}
                      type="button"
                      className={`frame-row ${active ? 'is-active' : ''}`}
                      style={{ height: FRAME_ROW_HEIGHT }}
                      aria-current={active ? 'true' : undefined}
                      title={`${frame.name} · ${FRAME_STATUS_LABELS[status]}`}
                      onClick={() => handleSelectFrame(frame.name)}
                    >
                      <span className="frame-row-index">
                        {number !== undefined ? String(number + 1).padStart(3, '0') : ''}
                      </span>
                      <span
                        className="status-dot"
                        style={{ backgroundColor: FRAME_STATUS_COLORS[status] }}
                        title={FRAME_STATUS_LABELS[status]}
                      />
                      <span className="frame-row-name">{frame.stem || frame.name}</span>
                      {(frame.ai_drafts ?? 0) > 0 ? (
                        <span
                          className="ai-tag sidebar-ai-tag"
                          title={`${frame.ai_drafts} 条 AI 草稿待复核`}
                        >
                          AI
                        </span>
                      ) : null}
                    </button>
                  );
                })}
              </div>
            </div>
          )}
        </div>
      </div>
    </aside>
  );
});
