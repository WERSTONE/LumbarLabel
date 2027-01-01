import {
  forwardRef,
  useCallback,
  useEffect,
  useImperativeHandle,
  useMemo,
  useRef,
  useState,
  type MouseEvent as ReactMouseEvent,
  type PointerEvent as ReactPointerEvent,
  type ReactNode,
} from 'react';
import { buildImageUrl } from '../api/client';
import type { ContextResponse, Point, TemplateVariant, Vertebra } from '../api/types';
import {
  clamp,
  handlePositions,
  nearestEdgePoint,
  nearestVertexIndex,
  normalizeDeg,
  pointInPolygon,
  radiusFromCentroid,
  transformTemplateGeometry,
} from '../geometry';
import {
  imageDisplayOptions,
  type Candidate,
  type ImageMode,
  type LabelMode,
  type TemplateDraft,
} from '../state';
import {
  shouldHideReplayMeasurement,
  type AgentGhost,
} from '../lib/agentProcess';
import {
  adjustActivityText,
  adjustStatusLabel,
  interpolateAdjustTransform,
  type ActiveAdjustHighlight,
  type AdjustFlash,
  type AdjustTransform,
} from '../lib/agentAdjust';
import { placeSelectionOverlay } from '../lib/canvasOverlay';
import { Icon } from './Icons';
import {
  RAD,
  drawAdjustHighlight,
  drawAgentGhost,
  drawCandidate,
  drawMeasurement,
  drawOnionMeasurement,
  drawTemplateDraft,
  type LabelRect,
  type Viewport,
} from './canvas/drawing';

const MIN_SCALE = 0.02;
const MAX_SCALE = 40;
const EMPTY_AGENT_GHOSTS: AgentGhost[] = [];

function selectTemplateVariant(
  variants: readonly TemplateVariant[] | undefined,
  version: number | null | undefined,
  source: string | null | undefined,
): TemplateVariant | null {
  if (!variants || variants.length === 0) return null;
  const matches = (variant: TemplateVariant) =>
    (version == null || variant.version === version) &&
    (source == null || variant.source_image === source);
  let found = variants.find(matches);
  if (!found && source != null) {
    found = variants.find((variant) => variant.source_image === source);
  }
  if (!found && version != null) {
    found = variants.find((variant) => variant.version === version);
  }
  return found ?? variants.find((variant) => variant.active) ?? variants[0] ?? null;
}

function selectGhostTemplate(
  variants: readonly TemplateVariant[] | undefined,
  ghost: AgentGhost,
): TemplateVariant | null {
  return selectTemplateVariant(variants, ghost.templateVersion, ghost.templateSource);
}

const ADJUST_TRANSITION_MS = 200;
const ADJUST_PULSE_FRAME_MS = 33;

function easeOutCubic(progress: number): number {
  const clamped = Math.min(1, Math.max(0, progress));
  return 1 - Math.pow(1 - clamped, 3);
}

function nowMs(): number {
  if (typeof performance !== 'undefined' && typeof performance.now === 'function') {
    return performance.now();
  }
  return Date.now();
}

interface AdjustAnimationState {
  key: string;
  jobId: string;
  vertebra: string;
  from: AdjustTransform;
  to: AdjustTransform;
  start: number;
  duration: number;
}

export interface CanvasHandle {
  fit: () => void;
  actualSize: () => void;
  zoomBy: (factor: number) => void;
}

interface DragState {
  kind: 'pan' | 'move' | 'rotate' | 'scale' | 'vertex';
  pointerId: number;
  startX: number;
  startY: number;
  startTx: number;
  startTy: number;
  offsetX: number;
  offsetY: number;
  templateRadius: number;
  vertexIndex?: number;
  moved?: boolean;
}

interface CanvasProps {
  context: ContextResponse | null;
  subject: string | null;
  series: string | null;
  frame: string | null;
  selected: Vertebra | null;
  overlay: boolean;
  invert: boolean;
  crosshair: boolean;
  onionSkin: boolean;
  labelMode: LabelMode;
  imageMode: ImageMode;
  candidate: Candidate | null;
  templateDraft: TemplateDraft | null;
  agentGhosts?: AgentGhost[];
  /** True while replaying a selected timeline step (hides duplicate LLM measurements). */
  agentReplay?: boolean;
  /** Floating selection composer/capsule anchored near the selected annotation. */
  selectionComposer?: ReactNode;
  /** Active adjust_annotation job for the current frame (breathing highlight + live preview). */
  adjustHighlight?: ActiveAdjustHighlight | null;
  /** Brief completion flash for a finished adjust_annotation job. */
  adjustFlash?: AdjustFlash | null;
  activeRepeat: string | null;
  imageNonce: number;
  contextLoading: boolean;
  contextError: string | null;
  onRetryContext: () => void;
  onSelect: (vertebra: Vertebra | null) => void;
  onEdit: (vertebra: Vertebra) => void;
  onCandidateTransform: (transform: Candidate['transform']) => void;
  onCandidateStage: (stage: 'place' | 'transform') => void;
  onZoomChange: (zoom: number) => void;
  onDraftAddPoint: (point: Point) => void;
  onDraftCloseContour: () => void;
  onDraftDragVertex: (index: number, point: Point) => void;
  onDraftInsertVertex: (edgeIndex: number, point: Point) => void;
  onDraftDeleteVertex: (index: number) => void;
  onDraftPickArcVertex: (index: number) => void;
}

export const Canvas = forwardRef<CanvasHandle, CanvasProps>(function Canvas(
  {
    context,
    subject,
    series,
    frame,
    selected,
    overlay,
    invert,
    crosshair,
    onionSkin,
    labelMode,
    imageMode,
    candidate,
    templateDraft,
    agentGhosts = EMPTY_AGENT_GHOSTS,
    agentReplay = false,
    selectionComposer = null,
    adjustHighlight = null,
    adjustFlash = null,
    activeRepeat,
    imageNonce,
    contextLoading,
    contextError,
    onRetryContext,
    onSelect,
    onEdit,
    onCandidateTransform,
    onCandidateStage,
    onZoomChange,
    onDraftAddPoint,
    onDraftCloseContour,
    onDraftDragVertex,
    onDraftInsertVertex,
    onDraftDeleteVertex,
    onDraftPickArcVertex,
  },
  ref,
) {
  const wrapperRef = useRef<HTMLDivElement>(null);
  const canvasRef = useRef<HTMLCanvasElement>(null);
  const imageRef = useRef<HTMLImageElement | null>(null);
  const imageInfoRef = useRef<{ width: number; height: number } | null>(null);
  const sizeRef = useRef({ w: 0, h: 0 });
  const viewportStateRef = useRef<Viewport>({ scale: 1, tx: 0, ty: 0 });
  const fittedRef = useRef(true);
  const pendingFitRef = useRef(false);
  const dragRef = useRef<DragState | null>(null);
  const hoverCanvasRef = useRef(false);
  const spaceDownRef = useRef(false);
  const cursorRef = useRef<{ x: number; y: number } | null>(null);
  const hoverRef = useRef<Vertebra | null>(null);
  const crosshairRef = useRef(crosshair);
  crosshairRef.current = crosshair;
  const rafRef = useRef<number | null>(null);
  const drawRef = useRef<() => void>(() => undefined);
  const loadTokenRef = useRef(0);
  const adjustHighlightRef = useRef<ActiveAdjustHighlight | null>(adjustHighlight ?? null);
  adjustHighlightRef.current = adjustHighlight ?? null;
  const adjustFlashRef = useRef<AdjustFlash | null>(adjustFlash ?? null);
  adjustFlashRef.current = adjustFlash ?? null;
  const adjustAnimRef = useRef<AdjustAnimationState | null>(null);
  const composerNodeRef = useRef<HTMLDivElement | null>(null);

  const [view, setView] = useState<Viewport>({ scale: 1, tx: 0, ty: 0 });
  const [size, setSize] = useState({ w: 0, h: 0 });
  const [imageInfo, setImageInfo] = useState<{ width: number; height: number } | null>(null);
  const [imageLoading, setImageLoading] = useState(false);
  const [imageError, setImageError] = useState<string | null>(null);
  const [loadNonce, setLoadNonce] = useState(0);
  const [dragKind, setDragKind] = useState<DragState['kind'] | null>(null);
  const [spaceDown, setSpaceDown] = useState(false);
  const [overlaySize, setOverlaySize] = useState({ w: 0, h: 0 });
  const [reducedMotion, setReducedMotion] = useState(() => {
    if (typeof window === 'undefined' || typeof window.matchMedia !== 'function') {
      return false;
    }
    return window.matchMedia('(prefers-reduced-motion: reduce)').matches;
  });

  viewportStateRef.current = view;

  useEffect(() => {
    if (typeof window === 'undefined' || typeof window.matchMedia !== 'function') {
      return;
    }
    const query = window.matchMedia('(prefers-reduced-motion: reduce)');
    const update = () => setReducedMotion(Boolean(query.matches));
    update();
    if (typeof query.addEventListener === 'function') {
      query.addEventListener('change', update);
      return () => query.removeEventListener('change', update);
    }
    if (typeof query.addListener === 'function') {
      query.addListener(update);
      return () => query.removeListener(update);
    }
    return undefined;
  }, []);

  const activeContext = useMemo(() => {
    if (!context || !subject || !series || !frame) return null;
    if (
      context.subject !== subject ||
      context.series !== series ||
      context.frame !== frame
    ) {
      return null;
    }
    return context;
  }, [context, subject, series, frame]);

  // Measure the floating composer so clamping uses its real width/height.
  const hasSelectionComposer = selectionComposer != null;
  useEffect(() => {
    const element = composerNodeRef.current;
    if (!element) return;
    const measure = () => {
      const w = element.offsetWidth;
      const h = element.offsetHeight;
      if (w <= 0 || h <= 0) return;
      setOverlaySize((previous) =>
        previous.w === w && previous.h === h ? previous : { w, h },
      );
    };
    measure();
    let observer: ResizeObserver | null = null;
    if (typeof ResizeObserver !== 'undefined') {
      observer = new ResizeObserver(measure);
      observer.observe(element);
    } else if (typeof window !== 'undefined') {
      window.addEventListener('resize', measure);
    }
    return () => {
      observer?.disconnect();
      if (typeof window !== 'undefined') {
        window.removeEventListener('resize', measure);
      }
    };
  }, [selected, activeContext, size.w, size.h, hasSelectionComposer]);

  const activeContextRef = useRef<ContextResponse | null>(activeContext);
  activeContextRef.current = activeContext;
  const candidateRef = useRef(candidate);
  candidateRef.current = candidate;
  const templateDraftRef = useRef(templateDraft);
  templateDraftRef.current = templateDraft;
  const agentGhostsRef = useRef(agentGhosts);
  agentGhostsRef.current = agentGhosts;

  const scheduleDraw = useCallback(() => {
    if (rafRef.current !== null) return;
    rafRef.current = window.requestAnimationFrame(() => {
      rafRef.current = null;
      drawRef.current();
    });
  }, []);

  const setHovered = useCallback(
    (next: Vertebra | null) => {
      if (hoverRef.current === next) return;
      hoverRef.current = next;
      scheduleDraw();
    },
    [scheduleDraw],
  );

  const fitViewport = useCallback((imgW: number, imgH: number): boolean => {
    const element = wrapperRef.current;
    if (!element || imgW <= 0 || imgH <= 0) return false;
    const w = element.clientWidth;
    const h = element.clientHeight;
    if (w <= 0 || h <= 0) return false;
    const margin = Math.max(14, Math.min(w, h) * 0.035);
    const scale = clamp(
      Math.min((w - 2 * margin) / imgW, (h - 2 * margin) / imgH),
      MIN_SCALE,
      MAX_SCALE,
    );
    setView({
      scale,
      tx: (w - imgW * scale) / 2,
      ty: (h - imgH * scale) / 2,
    });
    fittedRef.current = true;
    return true;
  }, []);

  useImperativeHandle(
    ref,
    () => ({
      fit: () => {
        const info = imageInfoRef.current;
        if (info) {
          pendingFitRef.current = false;
          fitViewport(info.width, info.height);
        }
      },
      actualSize: () => {
        const info = imageInfoRef.current;
        const element = wrapperRef.current;
        if (!info || !element) return;
        const w = element.clientWidth;
        const h = element.clientHeight;
        fittedRef.current = false;
        pendingFitRef.current = false;
        setView({
          scale: 1,
          tx: (w - info.width) / 2,
          ty: (h - info.height) / 2,
        });
      },
      zoomBy: (factor: number) => {
        const element = wrapperRef.current;
        if (!element) return;
        const w = element.clientWidth;
        const h = element.clientHeight;
        fittedRef.current = false;
        setView((current) => {
          const target = clamp(current.scale * factor, MIN_SCALE, MAX_SCALE);
          const k = target / current.scale;
          return {
            scale: target,
            tx: w / 2 - (w / 2 - current.tx) * k,
            ty: h / 2 - (h / 2 - current.ty) * k,
          };
        });
      },
    }),
    [fitViewport],
  );

  useEffect(() => {
    onZoomChange(view.scale);
  }, [view.scale, onZoomChange]);

  // Frame change: prepare for a fresh fit once the new image arrives.
  useEffect(() => {
    pendingFitRef.current = true;
    fittedRef.current = true;
    imageInfoRef.current = null;
    imageRef.current = null;
    setImageInfo(null);
    setImageError(null);
    dragRef.current = null;
    setDragKind(null);
  }, [subject, series, frame]);

  // Load the display image (reloads when invert or F5 nonce changes).
  useEffect(() => {
    if (!subject || !series || !frame) {
      imageRef.current = null;
      imageInfoRef.current = null;
      setImageInfo(null);
      setImageError(null);
      setImageLoading(false);
      return;
    }
    const token = loadTokenRef.current + 1;
    loadTokenRef.current = token;
    let cancelled = false;
    setImageLoading(true);
    setImageError(null);
    const img = new Image();
    img.decoding = 'async';
    img.onload = () => {
      if (cancelled || token !== loadTokenRef.current) return;
      const width = img.naturalWidth || img.width;
      const height = img.naturalHeight || img.height;
      imageRef.current = img;
      imageInfoRef.current = { width, height };
      setImageInfo({ width, height });
      setImageLoading(false);
      if (pendingFitRef.current) {
        pendingFitRef.current = false;
        const didFit = fitViewport(width, height);
        if (!didFit) pendingFitRef.current = true;
      }
      scheduleDraw();
    };
    img.onerror = () => {
      if (cancelled || token !== loadTokenRef.current) return;
      imageRef.current = null;
      imageInfoRef.current = null;
      setImageInfo(null);
      setImageLoading(false);
      setImageError('图像载入失败，请检查图像文件是否存在，或本地服务是否已启动。');
      scheduleDraw();
    };
    const display = imageDisplayOptions(imageMode);
    img.src = buildImageUrl({
      subject,
      series,
      frame,
      mode: 'display',
      invert,
      enhance: display.enhance,
      denoise: display.denoise,
      temporal_window: display.temporal_window,
      nonce: imageNonce || undefined,
      repeat: activeRepeat ?? undefined,
    });
    return () => {
      cancelled = true;
    };
  }, [subject, series, frame, invert, imageMode, activeRepeat, imageNonce, loadNonce, fitViewport, scheduleDraw]);

  // Track container size and keep fit mode in sync on resize.
  useEffect(() => {
    const element = wrapperRef.current;
    if (!element) return;
    const update = () => {
      const w = element.clientWidth;
      const h = element.clientHeight;
      sizeRef.current = { w, h };
      setSize((prev) => (prev.w === w && prev.h === h ? prev : { w, h }));
      const info = imageInfoRef.current;
      if (info) {
        if (pendingFitRef.current || fittedRef.current) {
          if (pendingFitRef.current) pendingFitRef.current = false;
          fitViewport(info.width, info.height);
        }
      }
      scheduleDraw();
    };
    update();
    if (typeof ResizeObserver === 'undefined') {
      window.addEventListener('resize', update);
      return () => window.removeEventListener('resize', update);
    }
    const observer = new ResizeObserver(update);
    observer.observe(element);
    return () => observer.disconnect();
  }, [fitViewport, scheduleDraw]);

  // Retry pending fit once both image and size are ready.
  useEffect(() => {
    const info = imageInfoRef.current;
    if (!info || size.w <= 0 || size.h <= 0) return;
    if (pendingFitRef.current) {
      pendingFitRef.current = false;
      fitViewport(info.width, info.height);
    }
  }, [size, imageInfo, fitViewport]);

  // Space-to-pan.
  useEffect(() => {
    const isTyping = (target: EventTarget | null): boolean => {
      if (!(target instanceof HTMLElement)) return false;
      return (
        target.isContentEditable ||
        Boolean(target.closest('input, textarea, select, [contenteditable="true"]'))
      );
    };
    const down = (event: KeyboardEvent) => {
      if (event.code !== 'Space' || event.defaultPrevented) return;
      if (event.isComposing || isTyping(event.target)) return;
      if (!hoverCanvasRef.current) return;
      // Space-to-pan must not steal Space from focused buttons/controls or
      // from an open dialog.
      if (document.querySelector('.modal-backdrop')) return;
      const active = document.activeElement;
      if (
        active instanceof HTMLElement &&
        active !== canvasRef.current &&
        active !== document.body &&
        active.matches('input, textarea, select, button, a, [role="combobox"], [contenteditable="true"]')
      ) {
        return;
      }
      if (
        event.target instanceof HTMLElement &&
        event.target.matches('input, textarea, select, button, a, [role="combobox"], [contenteditable="true"]')
      ) {
        return;
      }
      event.preventDefault();
      spaceDownRef.current = true;
      setSpaceDown(true);
    };
    const up = (event: KeyboardEvent) => {
      if (event.code !== 'Space') return;
      if (spaceDownRef.current) event.preventDefault();
      spaceDownRef.current = false;
      setSpaceDown(false);
    };
    const blur = () => {
      spaceDownRef.current = false;
      setSpaceDown(false);
    };
    window.addEventListener('keydown', down);
    window.addEventListener('keyup', up);
    window.addEventListener('blur', blur);
    return () => {
      window.removeEventListener('keydown', down);
      window.removeEventListener('keyup', up);
      window.removeEventListener('blur', blur);
    };
  }, []);

  // Wheel zoom around cursor (non-passive so the page does not scroll).
  useEffect(() => {
    const canvas = canvasRef.current;
    if (!canvas) return;
    const onWheel = (event: WheelEvent) => {
      if (!activeContextRef.current) return;
      event.preventDefault();
      const rect = canvas.getBoundingClientRect();
      const mx = event.clientX - rect.left;
      const my = event.clientY - rect.top;
      const factor = Math.exp(-clamp(event.deltaY, -300, 300) * 0.0015);
      fittedRef.current = false;
      setView((current) => {
        const target = clamp(current.scale * factor, MIN_SCALE, MAX_SCALE);
        const k = target / current.scale;
        return {
          scale: target,
          tx: mx - (mx - current.tx) * k,
          ty: my - (my - current.ty) * k,
        };
      });
    };
    canvas.addEventListener('wheel', onWheel, { passive: false });
    return () => canvas.removeEventListener('wheel', onWheel);
  }, []);

  // Drawing (all calls are scheduled into one rAF).
  drawRef.current = () => {
    const canvas = canvasRef.current;
    if (!canvas) return;
    const ctx = canvas.getContext('2d');
    if (!ctx) return;
    const { w, h } = sizeRef.current;
    if (w <= 0 || h <= 0) return;
    const dpr = window.devicePixelRatio || 1;
    const targetW = Math.max(1, Math.round(w * dpr));
    const targetH = Math.max(1, Math.round(h * dpr));
    if (canvas.width !== targetW || canvas.height !== targetH) {
      canvas.width = targetW;
      canvas.height = targetH;
    }
    ctx.setTransform(dpr, 0, 0, dpr, 0, 0);
    ctx.clearRect(0, 0, w, h);
    ctx.fillStyle = '#0b0c0d';
    ctx.fillRect(0, 0, w, h);

    const currentView = viewportStateRef.current;
    const img = imageRef.current;
    const info = imageInfoRef.current;
    if (img && info) {
      const imgW = info.width;
      const imgH = info.height;
      ctx.save();
      ctx.imageSmoothingEnabled = currentView.scale < 1.5;
      ctx.imageSmoothingQuality = 'high';
      ctx.drawImage(
        img,
        currentView.tx,
        currentView.ty,
        imgW * currentView.scale,
        imgH * currentView.scale,
      );
      ctx.restore();
      ctx.strokeStyle = 'rgba(255, 255, 255, 0.07)';
      ctx.lineWidth = 1;
      ctx.strokeRect(
        currentView.tx + 0.5,
        currentView.ty + 0.5,
        imgW * currentView.scale - 1,
        imgH * currentView.scale - 1,
      );
    }

    const project = (x: number, y: number): [number, number] => [
      x * currentView.scale + currentView.tx,
      y * currentView.scale + currentView.ty,
    ];

    // Crosshair reference lines.
    const cursor = cursorRef.current;
    if (crosshair && cursor && img && info) {
      const ix = clamp(
        (cursor.x - currentView.tx) / currentView.scale,
        0,
        info.width,
      );
      const iy = clamp(
        (cursor.y - currentView.ty) / currentView.scale,
        0,
        info.height,
      );
      const [px, py] = project(ix, iy);
      const left = currentView.tx;
      const right = currentView.tx + info.width * currentView.scale;
      const top = currentView.ty;
      const bottom = currentView.ty + info.height * currentView.scale;
      ctx.save();
      ctx.strokeStyle = 'rgba(255, 255, 255, 0.28)';
      ctx.lineWidth = 1;
      ctx.setLineDash([4, 4]);
      ctx.beginPath();
      ctx.moveTo(px, top);
      ctx.lineTo(px, bottom);
      ctx.moveTo(left, py);
      ctx.lineTo(right, py);
      ctx.stroke();
      ctx.setLineDash([]);
      ctx.strokeStyle = 'rgba(255, 255, 255, 0.55)';
      ctx.beginPath();
      ctx.arc(px, py, 3, 0, Math.PI * 2);
      ctx.stroke();
      ctx.restore();
    }

    const ctxData = activeContextRef.current;
    const draft = templateDraftRef.current;
    if (overlay && onionSkin && ctxData && !draft) {
      for (const measurement of Object.values(
        ctxData.previous_annotations ?? {},
      )) {
        drawOnionMeasurement(ctx, measurement, currentView, project);
      }
    }
    const cand = candidateRef.current;
    const ghosts = agentGhostsRef.current;
    const visibleFrame = frame;
    const visibleSeries = series;
    const frameGhosts = ghosts.filter((ghost) => {
      if (ghost.frame !== visibleFrame) return false;
      if (
        ghost.series != null &&
        visibleSeries != null &&
        ghost.series !== visibleSeries
      ) {
        return false;
      }
      return true;
    });
    const ghostVertebrae = new Set(frameGhosts.map((ghost) => ghost.vertebra));
    const manualLabelRects: LabelRect[] = [];

    if (overlay && ctxData && !draft) {
      const vertebrae = ctxData.frame_detail?.vertebrae ?? {};
      const activeCandidate = cand;
      for (const [vertebra, measurement] of Object.entries(vertebrae)) {
        if (activeCandidate && vertebra === activeCandidate.vertebra) continue;
        if (
          agentReplay &&
          shouldHideReplayMeasurement(
            measurement.source,
            vertebra,
            ghostVertebrae,
          )
        ) {
          continue;
        }
        const labelRect = drawMeasurement(
          ctx,
          measurement,
          vertebra,
          vertebra === selected,
          currentView,
          labelMode,
          project,
          vertebra === hoverRef.current && vertebra !== selected,
          { width: w, height: h },
        );
        if (labelRect) manualLabelRects.push(labelRect);
      }
    }

    const activeAdjust = adjustHighlightRef.current;
    const activeAdjustTarget = activeAdjust?.vertebra ?? null;
    if (overlay && ctxData && frameGhosts.length > 0) {
      for (const ghost of frameGhosts) {
        if (cand && cand.vertebra === ghost.vertebra) continue;
        if (draft && draft.vertebra === ghost.vertebra) continue;
        if (
          activeAdjustTarget &&
          ghost.frame === frame &&
          ghost.vertebra === activeAdjustTarget
        ) {
          // Live adjust preview replaces the folded ghost for the active target.
          continue;
        }
        const template = selectGhostTemplate(
          ctxData.templates?.[ghost.vertebra],
          ghost,
        );
        const anchor =
          ctxData.frame_detail?.missing?.[ghost.vertebra]?.anchor ??
          ctxData.frame_detail?.vertebrae?.[ghost.vertebra]?.centroid ??
          null;
        drawAgentGhost(ctx, ghost, template, currentView, project, {
          anchor,
          bounds: { width: w, height: h },
          occupied: manualLabelRects,
          compactLabel:
            frameGhosts.length >= 4 && ghost.state === 'candidate',
        });
      }
    }
    if (overlay && ctxData) {
      const flash = adjustFlashRef.current;
      const adjustTarget = activeAdjust?.vertebra ?? flash?.vertebra ?? null;
      if (adjustTarget) {
        const measurement =
          ctxData.frame_detail?.vertebrae?.[adjustTarget] ?? null;
        const preview = activeAdjust?.preview ?? null;
        let previewTransform: AdjustTransform | null = preview?.transform ?? null;
        let beforeTransform: AdjustTransform | null = preview?.before ?? null;
        if (activeAdjust && preview && previewTransform) {
          const clock = nowMs();
          const key = `${activeAdjust.jobId}:${activeAdjust.vertebra}:${preview.seq}:${previewTransform.cx.toFixed(
            1,
          )}:${previewTransform.cy.toFixed(1)}:${previewTransform.lam.toFixed(
            3,
          )}:${previewTransform.phi_deg.toFixed(1)}`;
          const previous = adjustAnimRef.current;
          if (!previous || previous.key !== key) {
            let from = previewTransform;
            if (
              previous &&
              previous.jobId === activeAdjust.jobId &&
              previous.vertebra === activeAdjust.vertebra
            ) {
              const previousProgress =
                reducedMotion || activeAdjust.paused
                  ? 1
                  : Math.min(1, Math.max(0, (clock - previous.start) / previous.duration));
              from = interpolateAdjustTransform(
                previous.from,
                previous.to,
                easeOutCubic(previousProgress),
              );
            } else if (preview.before) {
              from = preview.before;
            }
            adjustAnimRef.current = {
              key,
              jobId: activeAdjust.jobId,
              vertebra: activeAdjust.vertebra,
              from,
              to: previewTransform,
              start: clock,
              duration: ADJUST_TRANSITION_MS,
            };
          }
          const animation = adjustAnimRef.current;
          if (animation) {
            const progress =
              reducedMotion || activeAdjust.paused
                ? 1
                : Math.min(1, Math.max(0, (clock - animation.start) / animation.duration));
            previewTransform = interpolateAdjustTransform(
              animation.from,
              animation.to,
              easeOutCubic(progress),
            );
          }
        } else if (!activeAdjust) {
          adjustAnimRef.current = null;
          previewTransform = null;
          beforeTransform = null;
        }
        const template = selectTemplateVariant(
          ctxData.templates?.[adjustTarget],
          preview?.templateVersion ?? measurement?.template_version ?? null,
          preview?.templateSource ?? measurement?.template_source ?? null,
        );
        const clock = nowMs();
        const state = activeAdjust
          ? activeAdjust.paused
            ? 'paused'
            : activeAdjust.pausing
              ? 'pausing'
              : 'active'
          : 'done';
        const phase =
          !reducedMotion && (state === 'active' || state === 'pausing')
            ? (clock % 1600) / 1600
            : 0.35;
        drawAdjustHighlight(
          ctx,
          {
            vertebra: adjustTarget,
            state,
            phase,
            previewTransform,
            beforeTransform,
            template,
            measurement,
            action: preview?.action ?? null,
          },
          currentView,
          project,
          {
            bounds: { width: w, height: h },
            occupied: manualLabelRects,
          },
        );
      }
    }
    if (cand && ctxData && !draft) {
      drawCandidate(ctx, cand, currentView, project);
    }
    if (draft) {
      drawTemplateDraft(ctx, draft, currentView, project, cursorRef.current);
    }
  };

  useEffect(() => {
    scheduleDraw();
  }, [
    context,
    selected,
    overlay,
    crosshair,
    onionSkin,
    labelMode,
    candidate,
    templateDraft,
    agentGhosts,
    agentReplay,
    adjustHighlight,
    adjustFlash,
    selectionComposer,
    frame,
    series,
    view,
    size,
    imageInfo,
    scheduleDraw,
  ]);

  useEffect(() => {
    setHovered(null);
  }, [overlay, candidate, templateDraft, subject, series, frame, setHovered]);

  // Breathing pulse loop only while an active adjust target is visible and
  // motion is allowed. Paused / done states stay static.
  useEffect(() => {
    if (!adjustHighlight || adjustHighlight.paused) return;
    if (reducedMotion) return;
    if (size.w <= 0 || size.h <= 0) return;
    let frameId = 0;
    let lastDraw = 0;
    const tick = (timestamp: number) => {
      if (timestamp - lastDraw >= ADJUST_PULSE_FRAME_MS) {
        lastDraw = timestamp;
        scheduleDraw();
      }
      frameId = window.requestAnimationFrame(tick);
    };
    frameId = window.requestAnimationFrame(tick);
    return () => window.cancelAnimationFrame(frameId);
  }, [
    adjustHighlight,
    adjustHighlight?.jobId,
    adjustHighlight?.vertebra,
    adjustHighlight?.paused,
    reducedMotion,
    size.w,
    size.h,
    scheduleDraw,
  ]);

  useEffect(() => {
    return () => {
      if (rafRef.current !== null) window.cancelAnimationFrame(rafRef.current);
      loadTokenRef.current += 1;
    };
  }, []);

  const eventPoint = (event: { clientX: number; clientY: number }) => {
    const rect = canvasRef.current?.getBoundingClientRect();
    const left = rect?.left ?? 0;
    const top = rect?.top ?? 0;
    const sx = event.clientX - left;
    const sy = event.clientY - top;
    const currentView = viewportStateRef.current;
    return {
      sx,
      sy,
      ix: (sx - currentView.tx) / currentView.scale,
      iy: (sy - currentView.ty) / currentView.scale,
    };
  };

  const hitMeasurement = (ix: number, iy: number): Vertebra | null => {
    const ctxData = activeContextRef.current;
    if (!ctxData) return null;
    const currentView = viewportStateRef.current;
    const vertebrae = ctxData.frame_detail?.vertebrae ?? {};
    let best: Vertebra | null = null;
    let bestDist = Infinity;
    for (const [vertebra, measurement] of Object.entries(vertebrae)) {
      const dx = ix - measurement.centroid[0];
      const dy = iy - measurement.centroid[1];
      const dist = Math.hypot(dx, dy);
      const inside = pointInPolygon([ix, iy], measurement.contour);
      if ((inside || dist <= 30 / currentView.scale) && dist < bestDist) {
        best = vertebra as Vertebra;
        bestDist = dist;
      }
    }
    return best;
  };

  const handlePointerDown = (event: ReactPointerEvent<HTMLCanvasElement>) => {
    const ctxData = activeContextRef.current;
    if (!ctxData) return;
    const canvas = canvasRef.current;
    if (!canvas) return;
    const p = eventPoint(event);
    const currentView = viewportStateRef.current;

    if (event.button === 1 || (event.button === 0 && spaceDownRef.current)) {
      event.preventDefault();
      dragRef.current = {
        kind: 'pan',
        pointerId: event.pointerId,
        startX: event.clientX,
        startY: event.clientY,
        startTx: currentView.tx,
        startTy: currentView.ty,
        offsetX: 0,
        offsetY: 0,
        templateRadius: 1,
      };
      fittedRef.current = false;
      setDragKind('pan');
      canvas.setPointerCapture(event.pointerId);
      return;
    }
    if (event.button !== 0) return;

    const draft = templateDraftRef.current;
    if (draft) {
      if (draft.stage === 'contour') {
        if (event.altKey) return;
        if (draft.contour.length >= 3) {
          const first = draft.contour[0];
          if (
            Math.hypot(p.ix - first[0], p.iy - first[1]) <=
            12 / Math.max(currentView.scale, 1e-6)
          ) {
            onDraftCloseContour();
            return;
          }
        }
        const info = imageInfoRef.current;
        const width = info?.width ?? ctxData.image_size?.[0] ?? 0;
        const height = info?.height ?? ctxData.image_size?.[1] ?? 0;
        if (p.ix < 0 || p.iy < 0 || p.ix > width || p.iy > height) return;
        onDraftAddPoint([p.ix, p.iy]);
        return;
      }
      if (event.altKey) {
        const contour = draft.contour;
        const vertex = nearestVertexIndex(contour, [p.ix, p.iy]);
        const edge = nearestEdgePoint(contour, [p.ix, p.iy], true);
        const tolerance = 10 / Math.max(currentView.scale, 1e-6);
        if (
          vertex &&
          vertex.distance <= tolerance &&
          (!edge || vertex.distance <= edge.distance)
        ) {
          onDraftDeleteVertex(vertex.index);
          return;
        }
        if (edge && edge.distance <= tolerance) {
          onDraftInsertVertex(edge.index, edge.point);
          return;
        }
        return;
      }
      const vertex = nearestVertexIndex(draft.contour, [p.ix, p.iy]);
      if (vertex && vertex.distance <= 12 / Math.max(currentView.scale, 1e-6)) {
        dragRef.current = {
          kind: 'vertex',
          pointerId: event.pointerId,
          startX: event.clientX,
          startY: event.clientY,
          startTx: 0,
          startTy: 0,
          offsetX: 0,
          offsetY: 0,
          templateRadius: 1,
          vertexIndex: vertex.index,
          moved: false,
        };
        setDragKind('vertex');
        canvas.setPointerCapture(event.pointerId);
        return;
      }
      return;
    }

    const cand = candidateRef.current;
    if (cand) {
      if (cand.stage === 'place') {
        const info = imageInfoRef.current;
        const width = info?.width ?? ctxData.image_size?.[0] ?? 0;
        const height = info?.height ?? ctxData.image_size?.[1] ?? 0;
        onCandidateTransform({
          ...cand.transform,
          cx: clamp(p.ix, 0, width),
          cy: clamp(p.iy, 0, height),
        });
        onCandidateStage('transform');
        return;
      }
      const geom = transformTemplateGeometry(cand.template, cand.transform);
      const handles = handlePositions(
        geom.contour,
        geom.centroid,
        cand.transform.phi_deg,
      );
      const tolerance = 12 / currentView.scale;
      const distRotate = Math.hypot(p.ix - handles.rotate[0], p.iy - handles.rotate[1]);
      const distScale = Math.hypot(p.ix - handles.scale[0], p.iy - handles.scale[1]);
      if (distRotate <= tolerance) {
        dragRef.current = {
          kind: 'rotate',
          pointerId: event.pointerId,
          startX: event.clientX,
          startY: event.clientY,
          startTx: 0,
          startTy: 0,
          offsetX: 0,
          offsetY: 0,
          templateRadius: 1,
        };
        setDragKind('rotate');
        canvas.setPointerCapture(event.pointerId);
        return;
      }
      if (distScale <= tolerance) {
        const templateRadius = Math.max(
          radiusFromCentroid(cand.template.contour, cand.template.centroid),
          1e-6,
        );
        dragRef.current = {
          kind: 'scale',
          pointerId: event.pointerId,
          startX: event.clientX,
          startY: event.clientY,
          startTx: 0,
          startTy: 0,
          offsetX: 0,
          offsetY: 0,
          templateRadius,
        };
        setDragKind('scale');
        canvas.setPointerCapture(event.pointerId);
        return;
      }
      if (pointInPolygon([p.ix, p.iy], geom.contour)) {
        dragRef.current = {
          kind: 'move',
          pointerId: event.pointerId,
          startX: event.clientX,
          startY: event.clientY,
          startTx: 0,
          startTy: 0,
          offsetX: p.ix - cand.transform.cx,
          offsetY: p.iy - cand.transform.cy,
          templateRadius: 1,
        };
        setDragKind('move');
        canvas.setPointerCapture(event.pointerId);
        return;
      }
      return;
    }

    const hit = hitMeasurement(p.ix, p.iy);
    onSelect(hit);
  };

  const handlePointerMove = (event: ReactPointerEvent<HTMLCanvasElement>) => {
    const p = eventPoint(event);
    cursorRef.current = { x: p.sx, y: p.sy };
    if (crosshairRef.current) scheduleDraw();

    const drag = dragRef.current;
    if (drag) {
      setHovered(null);
      if (drag.kind === 'pan') {
        setView((current) => ({
          scale: current.scale,
          tx: drag.startTx + (event.clientX - drag.startX),
          ty: drag.startTy + (event.clientY - drag.startY),
        }));
        return;
      }
      if (drag.kind === 'vertex') {
        if (
          Math.hypot(event.clientX - drag.startX, event.clientY - drag.startY) > 3
        ) {
          drag.moved = true;
        }
        if (drag.moved && drag.vertexIndex !== undefined) {
          onDraftDragVertex(drag.vertexIndex, [p.ix, p.iy]);
        }
        return;
      }
      const cand = candidateRef.current;
      if (!cand) return;
      const transform = { ...cand.transform };
      if (drag.kind === 'move') {
        transform.cx = p.ix - drag.offsetX;
        transform.cy = p.iy - drag.offsetY;
      } else if (drag.kind === 'rotate') {
        const vx = p.ix - transform.cx;
        const vy = p.iy - transform.cy;
        if (Math.hypot(vx, vy) > 1e-6) {
          transform.phi_deg = normalizeDeg(Math.atan2(vy, vx) * RAD + 90);
        }
      } else if (drag.kind === 'scale') {
        const vx = p.ix - transform.cx;
        const vy = p.iy - transform.cy;
        const lam = Math.hypot(vx, vy) / Math.max(1.6 * drag.templateRadius, 1e-6);
        transform.lam = clamp(lam, 0.15, 8);
      }
      onCandidateTransform(transform);
      return;
    }

    if (templateDraftRef.current) {
      setHovered(null);
      scheduleDraw();
      return;
    }

    const cand = candidateRef.current;
    if (cand) {
      setHovered(null);
      if (cand.stage === 'place') {
        const ctxData = activeContextRef.current;
        const info = imageInfoRef.current;
        const width = info?.width ?? ctxData?.image_size?.[0] ?? 0;
        const height = info?.height ?? ctxData?.image_size?.[1] ?? 0;
        if (width > 0 && height > 0) {
          const cx = clamp(p.ix, 0, width);
          const cy = clamp(p.iy, 0, height);
          if (
            Math.abs(cx - cand.transform.cx) > 0.01 ||
            Math.abs(cy - cand.transform.cy) > 0.01
          ) {
            onCandidateTransform({ ...cand.transform, cx, cy });
          }
        }
      }
      return;
    }

    if (overlay) {
      const hit = hitMeasurement(p.ix, p.iy);
      setHovered(hit);
    } else {
      setHovered(null);
    }
  };

  const endDrag = (event: ReactPointerEvent<HTMLCanvasElement>) => {
    const drag = dragRef.current;
    if (drag) {
      try {
        if (canvasRef.current?.hasPointerCapture(event.pointerId)) {
          canvasRef.current.releasePointerCapture(event.pointerId);
        }
      } catch {
        // ignore capture release errors
      }
      dragRef.current = null;
      setDragKind(null);
      const draft = templateDraftRef.current;
      if (
        drag.kind === 'vertex' &&
        !drag.moved &&
        drag.vertexIndex !== undefined &&
        draft &&
        draft.stage === 'endplate'
      ) {
        onDraftPickArcVertex(drag.vertexIndex);
      }
    }
  };

  const handleDoubleClick = (
    event: ReactPointerEvent<HTMLCanvasElement> | ReactMouseEvent<HTMLCanvasElement>,
  ) => {
    if (candidateRef.current) return;
    const draft = templateDraftRef.current;
    if (draft) {
      if (draft.stage === 'contour') onDraftCloseContour();
      return;
    }
    const p = eventPoint(event);
    const hit = hitMeasurement(p.ix, p.iy);
    if (hit) onEdit(hit);
  };

  const retryLoad = () => {
    setImageError(null);
    setLoadNonce((value) => value + 1);
    onRetryContext();
  };

  const cursorStyle = useMemo(() => {
    if (dragKind === 'pan') return 'grabbing';
    if (spaceDown) return 'grab';
    if (templateDraft) {
      if (dragKind === 'vertex') return 'grabbing';
      return templateDraft.stage === 'contour' ? 'crosshair' : 'default';
    }
    if (candidate) return candidate.stage === 'place' ? 'crosshair' : 'move';
    if (crosshair) return 'crosshair';
    return 'default';
  }, [dragKind, spaceDown, candidate, templateDraft, crosshair]);

  const modeBadge = templateDraft
    ? templateDraft.stage === 'contour'
      ? {
          tone: 'is-draft',
          label: `新建 ${templateDraft.vertebra} 模板 · 点击加点`,
          detail: '点击添加顶点 · 点击起点/双击/回车闭合 · Esc 取消',
        }
      : templateDraft.stage === 'endplate'
        ? {
            tone: 'is-draft',
            label: `调整 ${templateDraft.vertebra} 轮廓 · 选上终板`,
            detail: '拖动顶点 · Alt+点击增删 · 点击上终板两端点 · Tab 弧段',
          }
        : {
            tone: 'is-draft',
            label: `${templateDraft.vertebra} 上终板 · 回车保存`,
            detail: 'Tab/X 切换弧段 · F 翻转方向 · 回车保存 · Esc 返回调整',
          }
    : candidate
      ? candidate.stage === 'place'
        ? {
            tone: 'is-place',
            label: `放置 ${candidate.vertebra} · 单击定位中心`,
            detail: '单击定位中心 · Esc 取消',
          }
        : {
            tone: 'is-transform',
            label: `调整 ${candidate.vertebra} · R 旋转 · S 缩放`,
            detail: '拖动平移 · R 旋转 · S 缩放 · 回车保存为已确认 · Esc 取消',
          }
      : null;

  const composerPosition = (() => {
    if (!selectionComposer || !activeContext || !selected) return null;
    const measurement = activeContext.frame_detail?.vertebrae?.[selected];
    if (!measurement) return null;
    const contour =
      measurement.contour.length >= 2
        ? measurement.contour
        : [measurement.centroid];
    const points = contour.map(([x, y]) => [
      x * view.scale + view.tx,
      y * view.scale + view.ty,
    ] as const);
    const xs = points.map(([x]) => x);
    const ys = points.map(([, y]) => y);
    const anchorBox = {
      minX: Math.min(...xs),
      minY: Math.min(...ys),
      maxX: Math.max(...xs),
      maxY: Math.max(...ys),
    };
    return placeSelectionOverlay({
      anchorBox,
      canvasWidth: size.w,
      canvasHeight: size.h,
      overlayWidth: overlaySize.w || 290,
      overlayHeight: overlaySize.h || 44,
    });
  })();

  const adjustPillText = adjustHighlight
    ? adjustHighlight.paused
      ? adjustStatusLabel(adjustHighlight)
      : `${adjustStatusLabel(adjustHighlight)} · ${adjustActivityText(adjustHighlight)}`
    : '';

  return (
    <div className="canvas-wrap" ref={wrapperRef}>
      <canvas
        ref={canvasRef}
        className="canvas"
        style={{ cursor: cursorStyle }}
        aria-label="影像与标注画布"
        aria-busy={imageLoading || contextLoading ? true : undefined}
        tabIndex={0}
        onPointerEnter={() => {
          hoverCanvasRef.current = true;
        }}
        onPointerLeave={() => {
          hoverCanvasRef.current = false;
          cursorRef.current = null;
          setHovered(null);
          if (crosshairRef.current || templateDraftRef.current) scheduleDraw();
        }}
        onPointerDown={handlePointerDown}
        onPointerMove={handlePointerMove}
        onPointerUp={endDrag}
        onPointerCancel={endDrag}
        onLostPointerCapture={() => {
          if (dragRef.current) {
            dragRef.current = null;
            setDragKind(null);
          }
        }}
        onDoubleClick={handleDoubleClick}
        onContextMenu={(event) => event.preventDefault()}
      />

      <div className="canvas-badges">
        {modeBadge ? (
          <div
            className={`mode-badge ${modeBadge.tone}`}
            title={modeBadge.detail}
            aria-label={`${modeBadge.label}：${modeBadge.detail}`}
          >
            {modeBadge.label}
          </div>
        ) : null}
        {onionSkin ? (
          <div className="canvas-pill onion-pill" role="status">
            <span className="onion-swatch" aria-hidden="true" />
            {activeContext?.previous_frame
              ? `上一帧轮廓 · ${activeContext.previous_frame}`
              : '上一帧轮廓 · 首帧无上一帧'}
          </div>
        ) : null}
        {adjustHighlight ? (
          <div
            className={`canvas-pill adjust-pill${adjustHighlight.paused ? ' is-paused' : ''}`}
            role="status"
            aria-live="polite"
          >
            <span className="adjust-pill-dot" aria-hidden="true" />
            {adjustPillText}
          </div>
        ) : null}
        {imageLoading ? (
          <div className="canvas-pill" role="status">
            <span className="spinner spinner-sm" /> 载入图像…
          </div>
        ) : null}
        {contextLoading && activeContext ? (
          <div className="canvas-pill" role="status">
            <span className="spinner spinner-sm" /> 同步标注…
          </div>
        ) : null}
      </div>

      {selectionComposer && composerPosition ? (
        <div
          ref={composerNodeRef}
          className="selection-composer-anchor"
          data-placement={composerPosition.placement}
          style={{
            left: `${composerPosition.left}px`,
            top: `${composerPosition.top}px`,
          }}
        >
          {selectionComposer}
        </div>
      ) : null}

      {imageError ? (
        <div className="canvas-empty" role="alert">
          <div className="empty-card empty-card-compact">
            <div className="empty-icon" aria-hidden="true">
              <Icon name="alert" size={24} />
            </div>
            <h2 className="empty-title">图像载入失败</h2>
            <p className="empty-message">{imageError}</p>
            <div className="empty-actions">
              <button
                type="button"
                className="btn btn-primary"
                onClick={retryLoad}
              >
                重试
              </button>
            </div>
          </div>
        </div>
      ) : contextError && !activeContext ? (
        <div className="canvas-empty" role="alert">
          <div className="empty-card empty-card-compact">
            <div className="empty-icon" aria-hidden="true">
              <Icon name="alert" size={24} />
            </div>
            <h2 className="empty-title">当前帧载入失败</h2>
            <p className="empty-message">{contextError}</p>
            <div className="empty-actions">
              <button type="button" className="btn btn-primary" onClick={retryLoad}>
                <Icon name="refresh" size={14} /> 重试
              </button>
            </div>
          </div>
        </div>
      ) : !subject || !series || !frame ? (
        <div className="canvas-empty">
          <div className="empty-card empty-card-compact">
            <div className="empty-icon" aria-hidden="true">
              <Icon name="folder" size={24} />
            </div>
            <h2 className="empty-title">选择一帧开始标注</h2>
            <p className="empty-message">从左侧选择对象、序列与帧，或使用底部帧序列快速切换。</p>
          </div>
        </div>
      ) : contextLoading && !activeContext ? (
        <div className="canvas-empty">
          <div className="empty-card empty-card-compact">
            <div className="empty-icon" aria-hidden="true">
              <span className="spinner" />
            </div>
            <h2 className="empty-title">正在载入标注…</h2>
            <p className="empty-message">读取当前帧标注与模板。</p>
          </div>
        </div>
      ) : null}
    </div>
  );
});
