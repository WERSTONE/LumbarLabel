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
} from 'react';
import { buildImageUrl } from '../api/client';
import type { ContextResponse, Measurement, Point, Vertebra } from '../api/types';
import {
  boundingBox,
  clamp,
  directedAngleDeg,
  fmtSigned,
  handlePositions,
  normalizeDeg,
  pointInPolygon,
  radiusFromCentroid,
  transformTemplateGeometry,
  wrapDeg,
} from '../geometry';
import type { Candidate, LabelMode } from '../state';
import { Icon } from './Icons';

const FONT_STACK =
  '-apple-system, BlinkMacSystemFont, "SF Pro Text", "Segoe UI", "Microsoft YaHei UI", sans-serif';

const C_CONFIRMED = '#30d158';
const C_DRAFT = '#64d2ff';
const C_SELECTED = '#ffd60a';
const C_ACCENT = '#0a84ff';
const C_ORANGE = '#ff9f0a';
const C_ROTATE = '#ff375f';
const C_SCALE = '#bf5af2';

const MIN_SCALE = 0.02;
const MAX_SCALE = 40;
const RAD = 180 / Math.PI;

export interface CanvasHandle {
  fit: () => void;
  actualSize: () => void;
  zoomBy: (factor: number) => void;
}

interface Viewport {
  scale: number;
  tx: number;
  ty: number;
}

interface DragState {
  kind: 'pan' | 'move' | 'rotate' | 'scale';
  pointerId: number;
  startX: number;
  startY: number;
  startTx: number;
  startTy: number;
  offsetX: number;
  offsetY: number;
  templateRadius: number;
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
  labelMode: LabelMode;
  candidate: Candidate | null;
  imageNonce: number;
  contextLoading: boolean;
  contextError: string | null;
  onRetryContext: () => void;
  onSelect: (vertebra: Vertebra | null) => void;
  onEdit: (vertebra: Vertebra) => void;
  onCandidateTransform: (transform: Candidate['transform']) => void;
  onCandidateStage: (stage: 'place' | 'transform') => void;
  onZoomChange: (zoom: number) => void;
}

function withAlpha(hex: string, alpha: number): string {
  const clean = hex.replace('#', '');
  if (clean.length !== 6) return hex;
  const r = parseInt(clean.slice(0, 2), 16);
  const g = parseInt(clean.slice(2, 4), 16);
  const b = parseInt(clean.slice(4, 6), 16);
  return `rgba(${r}, ${g}, ${b}, ${alpha})`;
}

function roundRectPath(
  ctx: CanvasRenderingContext2D,
  x: number,
  y: number,
  width: number,
  height: number,
  radius: number,
): void {
  const r = Math.min(radius, width / 2, height / 2);
  ctx.beginPath();
  ctx.moveTo(x + r, y);
  ctx.lineTo(x + width - r, y);
  ctx.quadraticCurveTo(x + width, y, x + width, y + r);
  ctx.lineTo(x + width, y + height - r);
  ctx.quadraticCurveTo(x + width, y + height, x + width - r, y + height);
  ctx.lineTo(x + r, y + height);
  ctx.quadraticCurveTo(x, y + height, x, y + height - r);
  ctx.lineTo(x, y + r);
  ctx.quadraticCurveTo(x, y, x + r, y);
  ctx.closePath();
}

function drawChip(
  ctx: CanvasRenderingContext2D,
  x: number,
  yTop: number,
  text: string,
  color: string,
  fontSize: number,
  chip = true,
): void {
  ctx.save();
  ctx.font = `600 ${fontSize}px ${FONT_STACK}`;
  ctx.textBaseline = 'middle';
  const padX = 5;
  const height = fontSize + 8;
  const width = ctx.measureText(text).width + padX * 2;
  if (chip) {
    roundRectPath(ctx, x, yTop, width, height, 4);
    ctx.fillStyle = 'rgba(7, 11, 16, 0.82)';
    ctx.fill();
    ctx.strokeStyle = withAlpha(color, 0.42);
    ctx.lineWidth = 1;
    ctx.stroke();
  } else {
    ctx.fillStyle = 'rgba(0, 0, 0, 0.75)';
    ctx.fillText(text, x + padX + 1, yTop + height / 2 + 1.5);
  }
  ctx.fillStyle = color;
  ctx.fillText(text, x + padX, yTop + height / 2 + 0.5);
  ctx.restore();
}

function drawDotCross(
  ctx: CanvasRenderingContext2D,
  x: number,
  y: number,
  color: string,
  radius = 6.5,
): void {
  ctx.save();
  ctx.strokeStyle = color;
  ctx.lineWidth = 1.8;
  ctx.lineCap = 'round';
  ctx.beginPath();
  ctx.moveTo(x - radius, y);
  ctx.lineTo(x + radius, y);
  ctx.moveTo(x, y - radius);
  ctx.lineTo(x, y + radius);
  ctx.stroke();
  ctx.fillStyle = color;
  ctx.beginPath();
  ctx.arc(x, y, 1.7, 0, Math.PI * 2);
  ctx.fill();
  ctx.restore();
}

function drawArrow(
  ctx: CanvasRenderingContext2D,
  cx: number,
  cy: number,
  angleDeg: number,
  length: number,
  color: string,
): void {
  const theta = angleDeg / RAD;
  const ux = Math.cos(theta);
  const uy = Math.sin(theta);
  const len = Math.max(length, 15);
  const tipX = cx + ux * len;
  const tipY = cy + uy * len;
  const head = Math.min(14, len * 0.45);
  const baseX = tipX - ux * head;
  const baseY = tipY - uy * head;
  const sideX = -uy * head * 0.45;
  const sideY = ux * head * 0.45;
  ctx.save();
  ctx.strokeStyle = color;
  ctx.fillStyle = color;
  ctx.lineWidth = 2.2;
  ctx.lineCap = 'round';
  ctx.beginPath();
  ctx.moveTo(cx, cy);
  ctx.lineTo(baseX, baseY);
  ctx.stroke();
  ctx.beginPath();
  ctx.moveTo(tipX, tipY);
  ctx.lineTo(baseX + sideX, baseY + sideY);
  ctx.lineTo(baseX - sideX, baseY - sideY);
  ctx.closePath();
  ctx.fill();
  ctx.restore();
}

function labelPosition(
  ctx: CanvasRenderingContext2D,
  contour: readonly Point[],
  view: Viewport,
  fontSize: number,
): { x: number; yTop: number } {
  const box = boundingBox(contour);
  const left = box.minX * view.scale + view.tx;
  const top = box.minY * view.scale + view.ty;
  const bottom = box.maxY * view.scale + view.ty;
  const height = fontSize + 8;
  let yTop = top - height - 6;
  if (yTop < 4) yTop = bottom + 6;
  let x = left;
  const maxWidth = Math.max(40, ctx.canvas.width); // rough guard; clipped by canvas anyway
  if (x > maxWidth) x = maxWidth - 1;
  return { x, yTop };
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
    labelMode,
    candidate,
    imageNonce,
    contextLoading,
    contextError,
    onRetryContext,
    onSelect,
    onEdit,
    onCandidateTransform,
    onCandidateStage,
    onZoomChange,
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
  const crosshairRef = useRef(crosshair);
  crosshairRef.current = crosshair;
  const rafRef = useRef<number | null>(null);
  const drawRef = useRef<() => void>(() => undefined);
  const loadTokenRef = useRef(0);

  const [view, setView] = useState<Viewport>({ scale: 1, tx: 0, ty: 0 });
  const [size, setSize] = useState({ w: 0, h: 0 });
  const [imageInfo, setImageInfo] = useState<{ width: number; height: number } | null>(null);
  const [imageLoading, setImageLoading] = useState(false);
  const [imageError, setImageError] = useState<string | null>(null);
  const [loadNonce, setLoadNonce] = useState(0);
  const [dragKind, setDragKind] = useState<DragState['kind'] | null>(null);
  const [spaceDown, setSpaceDown] = useState(false);

  viewportStateRef.current = view;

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

  const activeContextRef = useRef<ContextResponse | null>(activeContext);
  activeContextRef.current = activeContext;
  const candidateRef = useRef(candidate);
  candidateRef.current = candidate;

  const scheduleDraw = useCallback(() => {
    if (rafRef.current !== null) return;
    rafRef.current = window.requestAnimationFrame(() => {
      rafRef.current = null;
      drawRef.current();
    });
  }, []);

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
      setImageError('图像载入失败，请检查 API 或图像文件是否存在。');
      scheduleDraw();
    };
    img.src = buildImageUrl({
      subject,
      series,
      frame,
      mode: 'display',
      invert,
      enhance: true,
      nonce: imageNonce || undefined,
    });
    return () => {
      cancelled = true;
    };
  }, [subject, series, frame, invert, imageNonce, loadNonce, fitViewport, scheduleDraw]);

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
      if (event.code !== 'Space' || isTyping(event.target)) return;
      if (!hoverCanvasRef.current) return;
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
    if (overlay && ctxData) {
      const vertebrae = ctxData.frame_detail?.vertebrae ?? {};
      const activeCandidate = candidateRef.current;
      for (const [vertebra, measurement] of Object.entries(vertebrae)) {
        if (activeCandidate && vertebra === activeCandidate.vertebra) continue;
        drawMeasurement(
          ctx,
          measurement,
          vertebra,
          vertebra === selected,
          currentView,
          labelMode,
          project,
        );
      }
    }

    const cand = candidateRef.current;
    if (cand && ctxData) {
      drawCandidate(ctx, cand, currentView, project);
    }
  };

  useEffect(() => {
    scheduleDraw();
  }, [
    context,
    selected,
    overlay,
    crosshair,
    labelMode,
    candidate,
    view,
    size,
    imageInfo,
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
      if (drag.kind === 'pan') {
        setView((current) => ({
          scale: current.scale,
          tx: drag.startTx + (event.clientX - drag.startX),
          ty: drag.startTy + (event.clientY - drag.startY),
        }));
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

    const cand = candidateRef.current;
    if (cand && cand.stage === 'place') {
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
  };

  const endDrag = (event: ReactPointerEvent<HTMLCanvasElement>) => {
    if (dragRef.current) {
      try {
        if (canvasRef.current?.hasPointerCapture(event.pointerId)) {
          canvasRef.current.releasePointerCapture(event.pointerId);
        }
      } catch {
        // ignore capture release errors
      }
      dragRef.current = null;
      setDragKind(null);
    }
  };

  const handleDoubleClick = (
    event: ReactPointerEvent<HTMLCanvasElement> | ReactMouseEvent<HTMLCanvasElement>,
  ) => {
    if (candidateRef.current) return;
    const p = eventPoint(event);
    const hit = hitMeasurement(p.ix, p.iy);
    if (hit) onEdit(hit);
  };

  const cursorStyle = useMemo(() => {
    if (dragKind === 'pan') return 'grabbing';
    if (spaceDown) return 'grab';
    if (candidate) return candidate.stage === 'place' ? 'crosshair' : 'move';
    return 'default';
  }, [dragKind, spaceDown, candidate]);

  const modeBadge = candidate
    ? candidate.stage === 'place'
      ? `放置 ${candidate.vertebra} · 单击定位中心 · Esc 取消`
      : `调整 ${candidate.vertebra} · 拖动平移 · R 旋转 · S 缩放 · 回车确认 · Esc 取消`
    : null;

  return (
    <div className="canvas-wrap" ref={wrapperRef}>
      <canvas
        ref={canvasRef}
        className="canvas"
        style={{ cursor: cursorStyle }}
        aria-label="影像与标注画布"
        tabIndex={0}
        onPointerEnter={() => {
          hoverCanvasRef.current = true;
        }}
        onPointerLeave={() => {
          hoverCanvasRef.current = false;
          cursorRef.current = null;
          if (crosshairRef.current) scheduleDraw();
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
          <div className={`mode-badge ${candidate?.stage === 'place' ? 'is-place' : 'is-transform'}`}>
            {modeBadge}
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
                onClick={() => setLoadNonce((value) => value + 1)}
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
              <button type="button" className="btn btn-primary" onClick={onRetryContext}>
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
            <p className="empty-message">从左侧选择对象、序列与帧，或使用底部胶片快速切换。</p>
          </div>
        </div>
      ) : contextLoading && !activeContext ? (
        <div className="canvas-empty">
          <div className="empty-card empty-card-compact">
            <div className="empty-icon" aria-hidden="true">
              <span className="spinner" />
            </div>
            <h2 className="empty-title">正在载入标注…</h2>
            <p className="empty-message">读取当前帧上下文与模板。</p>
          </div>
        </div>
      ) : null}
    </div>
  );
});

function drawMeasurement(
  ctx: CanvasRenderingContext2D,
  measurement: Measurement,
  vertebra: string,
  selected: boolean,
  view: Viewport,
  labelMode: LabelMode,
  project: (x: number, y: number) => [number, number],
): void {
  if (measurement.contour.length < 2) return;
  const isDraft = measurement.review_state === 'draft';
  const statusColor = isDraft ? C_DRAFT : C_CONFIRMED;
  const color = selected ? C_SELECTED : statusColor;
  const points = measurement.contour.map(([x, y]) => project(x, y));
  const cx = measurement.centroid[0] * view.scale + view.tx;
  const cy = measurement.centroid[1] * view.scale + view.ty;

  ctx.save();
  ctx.lineJoin = 'round';
  ctx.lineCap = 'round';
  ctx.beginPath();
  points.forEach(([x, y], index) => {
    if (index === 0) ctx.moveTo(x, y);
    else ctx.lineTo(x, y);
  });
  ctx.closePath();
  if (selected) {
    ctx.fillStyle = withAlpha(C_SELECTED, 0.07);
    ctx.fill();
    ctx.strokeStyle = withAlpha(C_ACCENT, 0.42);
    ctx.lineWidth = 7;
    ctx.stroke();
  }
  ctx.strokeStyle = color;
  ctx.lineWidth = selected ? 2.4 : 1.7;
  ctx.stroke();
  ctx.restore();

  drawDotCross(ctx, cx, cy, color);

  const directionMissing =
    measurement.direction_status != null && measurement.direction_status !== 'measured';
  if (!directionMissing) {
    const length = Math.max(
      0.5 * Math.sqrt(Math.max(measurement.area_px2, 0)) * view.scale,
      16,
    );
    drawArrow(
      ctx,
      cx,
      cy,
      directedAngleDeg(measurement.angle_deg, measurement.sign),
      length,
      color,
    );
  }

  if (labelMode === 'off') return;
  const full = selected || labelMode === 'full';
  let label: string;
  if (!full) {
    label = vertebra;
  } else if (directionMissing) {
    label = `${vertebra}  方向缺失`;
  } else {
    label = `${vertebra}  ${fmtSigned(measurement.angle_deg, 1)}°`;
    if (measurement.transform) {
      label += `  ×${measurement.transform.lam.toFixed(3)}`;
    }
  }
  const fontSize = full ? 12 : 11;
  const pos = labelPosition(ctx, measurement.contour, view, fontSize);
  drawChip(ctx, pos.x, pos.yTop, label, color, fontSize);
}

function drawCandidate(
  ctx: CanvasRenderingContext2D,
  candidate: Candidate,
  view: Viewport,
  project: (x: number, y: number) => [number, number],
): void {
  const geom = transformTemplateGeometry(candidate.template, candidate.transform);
  if (geom.contour.length < 2) return;
  const points = geom.contour.map(([x, y]) => project(x, y));
  const cx = geom.centroid[0] * view.scale + view.tx;
  const cy = geom.centroid[1] * view.scale + view.ty;
  const color = C_ACCENT;

  ctx.save();
  ctx.lineJoin = 'round';
  ctx.lineCap = 'round';
  ctx.beginPath();
  points.forEach(([x, y], index) => {
    if (index === 0) ctx.moveTo(x, y);
    else ctx.lineTo(x, y);
  });
  ctx.closePath();
  if (candidate.stage === 'transform') {
    ctx.fillStyle = withAlpha(C_ACCENT, 0.09);
    ctx.fill();
  }
  ctx.strokeStyle = color;
  ctx.lineWidth = candidate.stage === 'transform' ? 2.2 : 2;
  if (candidate.stage === 'place') ctx.setLineDash([7, 5]);
  ctx.stroke();
  ctx.restore();

  // Endplate arc + endpoints.
  if (geom.endplate_points.length >= 2) {
    ctx.save();
    ctx.lineJoin = 'round';
    ctx.lineCap = 'round';
    ctx.beginPath();
    geom.endplate_points.forEach(([x, y], index) => {
      const [px, py] = project(x, y);
      if (index === 0) ctx.moveTo(px, py);
      else ctx.lineTo(px, py);
    });
    ctx.strokeStyle = C_ORANGE;
    ctx.lineWidth = 4;
    ctx.stroke();
    for (const endpoint of geom.endplate_endpoints ?? []) {
      const [px, py] = project(endpoint[0], endpoint[1]);
      ctx.beginPath();
      ctx.arc(px, py, 4, 0, Math.PI * 2);
      ctx.fillStyle = C_ORANGE;
      ctx.fill();
      ctx.strokeStyle = '#0b0c0d';
      ctx.lineWidth = 1.4;
      ctx.stroke();
    }
    ctx.restore();
  }

  drawDotCross(ctx, cx, cy, color);

  const length = Math.max(0.5 * Math.sqrt(Math.max(geom.area_px2, 0)) * view.scale, 16);
  drawArrow(ctx, cx, cy, geom.directed_angle_deg, length, color);

  if (candidate.stage === 'transform') {
    const handles = handlePositions(geom.contour, geom.centroid, candidate.transform.phi_deg);
    const rotate = project(handles.rotate[0], handles.rotate[1]);
    const scale = project(handles.scale[0], handles.scale[1]);
    ctx.save();
    ctx.strokeStyle = withAlpha(C_ACCENT, 0.65);
    ctx.lineWidth = 1.2;
    ctx.setLineDash([4, 4]);
    ctx.beginPath();
    ctx.moveTo(cx, cy);
    ctx.lineTo(rotate[0], rotate[1]);
    ctx.moveTo(cx, cy);
    ctx.lineTo(scale[0], scale[1]);
    ctx.stroke();
    ctx.setLineDash([]);
    // Rotate handle (circle).
    ctx.beginPath();
    ctx.arc(rotate[0], rotate[1], 7.5, 0, Math.PI * 2);
    ctx.fillStyle = C_ROTATE;
    ctx.fill();
    ctx.strokeStyle = '#0b0c0d';
    ctx.lineWidth = 1.5;
    ctx.stroke();
    // Scale handle (square).
    ctx.fillStyle = C_SCALE;
    ctx.fillRect(scale[0] - 7, scale[1] - 7, 14, 14);
    ctx.strokeStyle = '#0b0c0d';
    ctx.strokeRect(scale[0] - 7, scale[1] - 7, 14, 14);
    ctx.restore();

    drawChip(ctx, rotate[0] + 11, rotate[1] - 20, '旋转 R', C_ROTATE, 11, false);
    drawChip(ctx, scale[0] + 12, scale[1] - 7, '缩放 S', C_SCALE, 11, false);
  }

  const label = `${candidate.vertebra}  ×${candidate.transform.lam.toFixed(3)}  ${fmtSigned(
    wrapDeg(candidate.template.angle_deg + candidate.transform.phi_deg),
    1,
  )}°`;
  const pos = labelPosition(ctx, geom.contour, view, 12);
  drawChip(ctx, pos.x, pos.yTop, label, color, 12);
}
