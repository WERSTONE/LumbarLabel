import {
  useCallback,
  useEffect,
  useRef,
  useState,
  type FocusEvent as ReactFocusEvent,
} from 'react';
import { VERTEBRAE, type Vertebra } from '../api/types';
import { modifierLabel } from '../env';
import {
  IMAGE_MODE_OPTIONS,
  type ImageMode,
  type LabelMode,
  type TemplateDraft,
} from '../state';
import { Dropdown } from './Dropdown';
import { Icon } from './Icons';

interface ToolbarProps {
  hasFrame: boolean;
  vertebra: Vertebra;
  onSelectVertebra: (vertebra: Vertebra) => void;
  templateSet: Set<string>;
  recordedSet: Set<string>;
  candidateActive: boolean;
  candidateVertebra: Vertebra | null;
  templateDraft: TemplateDraft | null;
  hasTemplate: boolean;
  canSaveTemplate: boolean;
  canToggleArcLong: boolean;
  canSaveDraft: boolean;
  saveDraftDisabledReason?: string;
  canConfirm: boolean;
  canDelete: boolean;
  canMissing: boolean;
  canFlip: boolean;
  busy: string | null;
  onPlaceTemplate: () => void;
  onNewTemplate: () => void;
  onSaveTemplate: () => void;
  onCancelDraft: () => void;
  onToggleArcLong: () => void;
  onCancelCandidate: () => void;
  onFlip: () => void;
  invert: boolean;
  overlay: boolean;
  crosshair: boolean;
  onionSkin: boolean;
  labelMode: LabelMode;
  imageMode: ImageMode;
  onToggleInvert: () => void;
  onToggleOverlay: () => void;
  onToggleCrosshair: () => void;
  onToggleOnionSkin: () => void;
  onLabelModeChange: (mode: LabelMode) => void;
  onImageModeChange: (mode: ImageMode) => void;
  zoom: number;
  onZoomIn: () => void;
  onZoomOut: () => void;
  onFit: () => void;
  onActualSize: () => void;
  onSaveDraft: () => void;
  onConfirm: () => void;
  onDelete: () => void;
  onMissing: () => void;
  repeatId?: string | null;
}

const LABEL_OPTIONS = [
  { value: 'full', label: '标签 · 完整' },
  { value: 'compact', label: '标签 · 简洁' },
  { value: 'off', label: '标签 · 隐藏' },
];

export function Toolbar({
  hasFrame,
  vertebra,
  onSelectVertebra,
  templateSet,
  recordedSet,
  candidateActive,
  candidateVertebra,
  templateDraft,
  hasTemplate,
  canSaveTemplate,
  canToggleArcLong,
  canSaveDraft,
  saveDraftDisabledReason,
  canConfirm,
  canDelete,
  canMissing,
  canFlip,
  busy,
  onPlaceTemplate,
  onNewTemplate,
  onSaveTemplate,
  onCancelDraft,
  onToggleArcLong,
  onCancelCandidate,
  onFlip,
  invert,
  overlay,
  crosshair,
  onionSkin,
  labelMode,
  imageMode,
  onToggleInvert,
  onToggleOverlay,
  onToggleCrosshair,
  onToggleOnionSkin,
  onLabelModeChange,
  onImageModeChange,
  zoom,
  onZoomIn,
  onZoomOut,
  onFit,
  onActualSize,
  onSaveDraft,
  onConfirm,
  onDelete,
  onMissing,
  repeatId = null,
}: ToolbarProps) {
  const locked = Boolean(busy);
  const mod = modifierLabel();
  const templatesLocked = Boolean(repeatId);
  const saveDraftTitle =
    !canSaveDraft && saveDraftDisabledReason
      ? saveDraftDisabledReason
      : '保存草稿（不确认）';

  const scrollRef = useRef<HTMLDivElement>(null);
  const trackRef = useRef<HTMLDivElement>(null);
  const [scrollState, setScrollState] = useState({ left: false, right: false });

  const updateScrollState = useCallback(() => {
    const node = scrollRef.current;
    if (!node) return;
    const maxScroll = node.scrollWidth - node.clientWidth;
    const overflow = maxScroll > 1;
    const left = overflow && node.scrollLeft > 1;
    const right = overflow && node.scrollLeft < maxScroll - 1;
    setScrollState((prev) =>
      prev.left === left && prev.right === right ? prev : { left, right },
    );
  }, []);

  useEffect(() => {
    updateScrollState();
    const node = scrollRef.current;
    if (!node) return;
    const track = trackRef.current;
    node.addEventListener('scroll', updateScrollState, { passive: true });
    window.addEventListener('resize', updateScrollState);
    let observer: ResizeObserver | null = null;
    if (typeof ResizeObserver !== 'undefined') {
      observer = new ResizeObserver(updateScrollState);
      observer.observe(node);
      if (track) observer.observe(track);
    }
    return () => {
      node.removeEventListener('scroll', updateScrollState);
      window.removeEventListener('resize', updateScrollState);
      observer?.disconnect();
    };
  }, [
    updateScrollState,
    templateDraft,
    candidateActive,
    hasFrame,
    hasTemplate,
    templatesLocked,
    zoom,
  ]);

  useEffect(() => {
    const node = scrollRef.current;
    if (!node) return;
    const onWheel = (event: WheelEvent) => {
      if (event.ctrlKey) return;
      const maxScroll = node.scrollWidth - node.clientWidth;
      if (maxScroll <= 1) return;
      const unit =
        event.deltaMode === 1
          ? 16
          : event.deltaMode === 2
            ? node.clientWidth || window.innerWidth || 1
            : 1;
      const deltaX = event.deltaX * unit;
      const deltaY = event.deltaY * unit;
      const delta = Math.abs(deltaX) >= Math.abs(deltaY) ? deltaX : deltaY;
      if (delta === 0) return;
      event.preventDefault();
      node.scrollLeft = Math.min(
        maxScroll,
        Math.max(0, node.scrollLeft + delta),
      );
      updateScrollState();
    };
    node.addEventListener('wheel', onWheel, { passive: false });
    return () => node.removeEventListener('wheel', onWheel);
  }, [updateScrollState]);

  const scrollByStep = useCallback(
    (direction: -1 | 1) => {
      const node = scrollRef.current;
      if (!node) return;
      const delta = direction * 160;
      const maxScroll = Math.max(0, node.scrollWidth - node.clientWidth);
      const reducedMotion =
        typeof window.matchMedia === 'function' &&
        window.matchMedia('(prefers-reduced-motion: reduce)').matches;
      if (!reducedMotion && typeof node.scrollBy === 'function') {
        try {
          node.scrollBy({ left: delta, behavior: 'smooth' });
          updateScrollState();
          return;
        } catch {
          // Fall through to direct scrollLeft update.
        }
      }
      node.scrollLeft = Math.min(
        maxScroll,
        Math.max(0, node.scrollLeft + delta),
      );
      updateScrollState();
    },
    [updateScrollState],
  );

  const handleScrollFocus = (event: ReactFocusEvent<HTMLDivElement>) => {
    const target = event.target as HTMLElement | null;
    if (!target || target === event.currentTarget) return;
    if (typeof target.scrollIntoView === 'function') {
      target.scrollIntoView({ block: 'nearest', inline: 'nearest' });
    }
  };

  return (
    <div className="toolbar" role="toolbar" aria-label="标注工具栏">
      <div className="toolbar-zone toolbar-left-zone" role="group" aria-label="椎体选择">
        <div className="tool-group vertebra-group" role="group" aria-label="活动椎体">
        {VERTEBRAE.map((level, index) => {
          const isActive = level === vertebra;
          const hasTpl = templateSet.has(level);
          const recorded = recordedSet.has(level);
          const disabled = candidateActive && candidateVertebra !== null && candidateVertebra !== level;
          return (
            <button
              key={level}
              type="button"
              className={`seg-btn ${isActive ? 'is-active' : ''}`}
              aria-pressed={isActive}
              disabled={disabled}
              title={`${level}（${index + 1}）${hasTpl ? ' · 有模板' : ' · 无模板'}${
                recorded ? ' · 本帧已记录' : ''
              }`}
              onClick={() => onSelectVertebra(level)}
            >
              <span className="seg-label">{level}</span>
              <span className="seg-dots" aria-hidden="true">
                {hasTpl ? <span className="seg-dot seg-dot-template" /> : null}
                {recorded ? <span className="seg-dot seg-dot-recorded" /> : null}
              </span>
            </button>
          );
        })}
        </div>
      </div>

      <div className="toolbar-zone toolbar-center-zone" role="group" aria-label="工具">
      <div
        ref={scrollRef}
        className="toolbar-center-scroll"
        role="region"
        aria-label="工具滚动区"
        onFocus={handleScrollFocus}
      >
      <div ref={trackRef} className="toolbar-center-track">
      <div className="tool-group template-group" role="group" aria-label="模板操作">
        {templateDraft ? (
          <>
            <span className="tool-mode-chip" title="模板编辑中">
              <Icon name="polygon" size={14} />
              <span className="btn-label">模板编辑</span>
            </span>
            {canToggleArcLong ? (
              <button
                type="button"
                className="btn toolbar-arc-btn"
                disabled={locked}
                title={`切换上终板长短弧（当前：${templateDraft.arcLong ? '长弧' : '短弧'}，Tab / X）`}
                onClick={onToggleArcLong}
              >
                <Icon name="branch" size={15} />
                <span className="btn-label">{templateDraft.arcLong ? '长弧' : '短弧'}</span>
              </button>
            ) : null}
          </>
        ) : candidateActive ? (
          <>
            <button
              type="button"
              className="btn btn-accent-soft"
              disabled={locked}
              title="取消当前放置/调整（Esc）"
              onClick={onCancelCandidate}
            >
              <Icon name="x" size={14} />
              <span className="btn-label">取消</span>
            </button>
          </>
        ) : (
          <>
            <button
              type="button"
              className="btn toolbar-place-btn"
              aria-label="放置模板"
              disabled={!hasFrame || !hasTemplate || locked}
              title={hasTemplate ? '放置模板（T），再单击定位中心' : '当前椎体还没有模板'}
              onClick={onPlaceTemplate}
            >
              <Icon name="template" size={15} />
              <span className="btn-label">放置模板</span>
            </button>
            <button
              type="button"
              className="btn icon-btn"
              disabled={!hasFrame || locked || templatesLocked}
              aria-label="新建模板"
              title={
                templatesLocked
                  ? '盲标模式下不可新建/修改共享模板，请先退出盲标'
                  : '新建模板（当前椎体）'
              }
              onClick={onNewTemplate}
            >
              <Icon name="polygon" size={15} />
            </button>
          </>
        )}
        <button
          type="button"
          className="btn icon-btn"
          disabled={!canFlip || locked}
          aria-label="翻转方向"
          title={templateDraft ? '翻转模板方向（F）' : '翻转方向（F）'}
          onClick={onFlip}
        >
          <Icon name="flip" size={15} />
        </button>
      </div>

      <span className="tool-divider" aria-hidden="true" />

      <div className="tool-group" role="group" aria-label="视图">
        <button
          type="button"
          className={`btn icon-btn ${invert ? 'is-active' : ''}`}
          aria-pressed={invert}
          disabled={!hasFrame}
          aria-label="反色显示"
          title="反色显示（I）"
          onClick={onToggleInvert}
        >
          <Icon name="contrast" size={15} />
        </button>
        <button
          type="button"
          className={`btn icon-btn ${overlay ? 'is-active' : ''}`}
          aria-pressed={overlay}
          aria-label="显示已有标注"
          title="显示/隐藏已有标注（H）"
          onClick={onToggleOverlay}
        >
          <Icon name={overlay ? 'eye' : 'eyeOff'} size={15} />
        </button>
        <button
          type="button"
          className={`btn icon-btn ${crosshair ? 'is-active' : ''}`}
          aria-pressed={crosshair}
          aria-label="十字参考线"
          title="十字参考线（G）"
          onClick={onToggleCrosshair}
        >
          <Icon name="crosshair" size={15} />
        </button>
        <button
          type="button"
          className={`btn icon-btn ${onionSkin ? 'is-active' : ''}`}
          aria-pressed={onionSkin}
          aria-label="上一帧轮廓"
          title="上一帧轮廓（O）"
          onClick={onToggleOnionSkin}
        >
          <Icon name="layers" size={15} />
        </button>
        <Dropdown
          value={labelMode}
          options={LABEL_OPTIONS}
          onChange={(value) => onLabelModeChange(value as LabelMode)}
          ariaLabel="轮廓标签显示"
          className="toolbar-dropdown"
          size="sm"
          title="轮廓标签显示"
          leadingIcon="tag"
        />
        <Dropdown
          value={imageMode}
          options={IMAGE_MODE_OPTIONS}
          onChange={(value) => onImageModeChange(value as ImageMode)}
          ariaLabel="图像处理模式"
          className="toolbar-dropdown image-mode-dropdown"
          size="sm"
          title="低剂量图像处理：增强/去噪/时域平均"
          leadingIcon="contrast"
        />
      </div>

      <span className="tool-divider" aria-hidden="true" />

      <div className="tool-group zoom-group" role="group" aria-label="缩放">
        <button
          type="button"
          className="btn icon-btn"
          disabled={!hasFrame}
          aria-label="缩小"
          title="缩小"
          onClick={onZoomOut}
        >
          <Icon name="minus" size={14} />
        </button>
        <span className="zoom-readout" aria-live="off" title="当前缩放">
          {hasFrame && zoom > 0 ? `${Math.round(zoom * 100)}%` : '—'}
        </span>
        <button
          type="button"
          className="btn icon-btn"
          disabled={!hasFrame}
          aria-label="放大"
          title="放大"
          onClick={onZoomIn}
        >
          <Icon name="plus" size={14} />
        </button>
        <button
          type="button"
          className="btn toolbar-fit-btn"
          disabled={!hasFrame}
          aria-label="适合窗口"
          title={`适合窗口（${mod}+0）`}
          onClick={onFit}
        >
          <Icon name="fit" size={15} />
          <span className="btn-label">适合</span>
        </button>
        <button
          type="button"
          className="btn btn-11"
          disabled={!hasFrame}
          title={`原始像素比例（${mod}+1）`}
          onClick={onActualSize}
        >
          1:1
        </button>
      </div>
      </div>
      </div>
      {scrollState.left ? (
        <>
          <span
            className="toolbar-scroll-fade toolbar-scroll-fade-left"
            aria-hidden="true"
          />
          <button
            type="button"
            className="toolbar-scroll-btn toolbar-scroll-btn-left"
            aria-label="向左滚动工具栏"
            title="向左滚动"
            onClick={() => scrollByStep(-1)}
          >
            <Icon name="chevronDown" size={14} />
          </button>
        </>
      ) : null}
      {scrollState.right ? (
        <>
          <span
            className="toolbar-scroll-fade toolbar-scroll-fade-right"
            aria-hidden="true"
          />
          <button
            type="button"
            className="toolbar-scroll-btn toolbar-scroll-btn-right"
            aria-label="向右滚动工具栏"
            title="向右滚动"
            onClick={() => scrollByStep(1)}
          >
            <Icon name="chevronDown" size={14} />
          </button>
        </>
      ) : null}
      </div>

      <div className="toolbar-zone toolbar-right-zone" role="group" aria-label="提交动作">
      {templateDraft ? (
        <div className="tool-group actions-group" role="group" aria-label="模板保存">
          <button
            type="button"
            className="btn btn-primary"
            aria-label="保存模板"
            disabled={!canSaveTemplate || locked}
            title="保存模板（Enter）"
            onClick={onSaveTemplate}
          >
            <Icon name="check" size={15} />
            <span className="btn-label">保存模板</span>
          </button>
          <button
            type="button"
            className="btn btn-accent-soft"
            aria-label="取消模板编辑"
            disabled={locked}
            title="取消模板编辑（Esc）"
            onClick={onCancelDraft}
          >
            <Icon name="x" size={14} />
            <span className="btn-label">取消</span>
          </button>
        </div>
      ) : (
        <div className="tool-group actions-group" role="group" aria-label="标注操作">
          <button
            type="button"
            className="btn"
            aria-label="保存草稿"
            disabled={!canSaveDraft || locked}
            title={saveDraftTitle}
            onClick={onSaveDraft}
          >
            <Icon name="save" size={15} />
            <span className="btn-label">保存草稿</span>
          </button>
          <button
            type="button"
            className="btn btn-primary"
            aria-label="确认"
            disabled={!canConfirm || locked}
            title="保存为已确认（Enter）"
            onClick={onConfirm}
          >
            <Icon name="check" size={15} />
            <span className="btn-label">确认</span>
          </button>
          <button
            type="button"
            className="btn icon-btn"
            disabled={!canMissing || locked}
            aria-label="标记缺失"
            title="标记/修改缺失（M）"
            onClick={onMissing}
          >
            <Icon name="target" size={15} />
          </button>
          <button
            type="button"
            className="btn icon-btn btn-danger-ghost"
            disabled={!canDelete || locked}
            aria-label="删除选中标注"
            title="删除选中标注（Delete）"
            onClick={onDelete}
          >
            <Icon name="trash" size={15} />
          </button>
        </div>
      )}
      </div>
    </div>
  );
}
