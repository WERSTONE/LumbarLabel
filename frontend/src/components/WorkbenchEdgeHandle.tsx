import {
  useCallback,
  useEffect,
  useId,
  useRef,
  useState,
  type KeyboardEvent as ReactKeyboardEvent,
  type MouseEvent as ReactMouseEvent,
  type PointerEvent as ReactPointerEvent,
} from 'react';
import {
  clampPanelSize,
  COLLAPSE_THRESHOLD,
  DRAG_CLICK_THRESHOLD,
  KEYBOARD_STEP,
  type WorkbenchEdge,
  type WorkbenchPanel,
} from '../lib/workbenchLayout';
import type { WorkbenchSizeOptions } from '../hooks/useWorkbenchPanels';

const HOVER_INTENT_MS = 150;

export interface WorkbenchEdgeHandleProps {
  id?: string;
  edge: WorkbenchEdge;
  panel: WorkbenchPanel;
  controlsId: string;
  collapsed: boolean;
  size: number;
  customSize: number | null;
  min: number;
  max: number;
  label: string;
  tooltip: string;
  onPreviewSize: (size: number, options?: WorkbenchSizeOptions) => void;
  onCommitSize: (size: number) => void;
  onSetCustomSize: (size: number | null) => void;
  onSetCollapsed: (collapsed: boolean) => void;
}

interface DragSession {
  pointerId: number;
  edge: WorkbenchEdge;
  panel: WorkbenchPanel;
  startCoord: number;
  startSize: number;
  startCustomSize: number | null;
  startCollapsed: boolean;
  moved: boolean;
  lastSize: number;
  liveCollapsed: boolean;
}

function signedDelta(session: DragSession, coord: number): number {
  if (session.edge === 'left') return coord - session.startCoord;
  if (session.edge === 'right') return session.startCoord - coord;
  return session.startCoord - coord;
}

const ARROW_PATHS: Record<WorkbenchEdge, string> = {
  // Left handle expands to the right, right handle expands to the left, bottom expands upward.
  left: 'M6.2 4 10.2 8l-4 4',
  right: 'M9.8 4 5.8 8l4 4',
  bottom: 'M4 9.6 8 5.6l4 4',
};

export function WorkbenchEdgeHandle({
  id,
  edge,
  panel,
  controlsId,
  collapsed,
  size,
  customSize,
  min,
  max,
  label,
  tooltip,
  onPreviewSize,
  onCommitSize,
  onSetCustomSize,
  onSetCollapsed,
}: WorkbenchEdgeHandleProps) {
  const handleRef = useRef<HTMLDivElement>(null);
  const sessionRef = useRef<DragSession | null>(null);
  const hoverTimerRef = useRef<number | null>(null);
  const escListenerRef = useRef<((event: KeyboardEvent) => void) | null>(null);
  const suppressClickRef = useRef(false);
  const suppressTimerRef = useRef<number | null>(null);
  const tooltipId = useId();
  const [hoverReady, setHoverReady] = useState(false);
  const [dragging, setDragging] = useState(false);

  const propsRef = useRef({
    edge,
    panel,
    controlsId,
    collapsed,
    size,
    customSize,
    min,
    max,
    onPreviewSize,
    onCommitSize,
    onSetCustomSize,
    onSetCollapsed,
  });
  propsRef.current = {
    edge,
    panel,
    controlsId,
    collapsed,
    size,
    customSize,
    min,
    max,
    onPreviewSize,
    onCommitSize,
    onSetCustomSize,
    onSetCollapsed,
  };

  const clearHoverTimer = useCallback(() => {
    if (hoverTimerRef.current !== null) {
      window.clearTimeout(hoverTimerRef.current);
      hoverTimerRef.current = null;
    }
  }, []);

  const detachEscListener = useCallback(() => {
    if (escListenerRef.current) {
      window.removeEventListener('keydown', escListenerRef.current, true);
      escListenerRef.current = null;
    }
  }, []);

  const suppressNextClick = useCallback(() => {
    suppressClickRef.current = true;
    if (suppressTimerRef.current !== null) {
      window.clearTimeout(suppressTimerRef.current);
    }
    suppressTimerRef.current = window.setTimeout(() => {
      suppressTimerRef.current = null;
      suppressClickRef.current = false;
    }, 0);
  }, []);

  const endSession = useCallback(() => {
    detachEscListener();
    sessionRef.current = null;
    setDragging(false);
  }, [detachEscListener]);

  const ensureFocusNotLost = useCallback(() => {
    const handle = handleRef.current;
    if (!handle) return;
    const pane = document.getElementById(propsRef.current.controlsId);
    const active = document.activeElement;
    if (active && pane && pane !== handle && pane.contains(active)) {
      handle.focus({ preventScroll: true });
    }
  }, []);

  const restoreStart = useCallback((session: DragSession) => {
    const current = propsRef.current;
    current.onSetCustomSize(session.startCustomSize);
    current.onSetCollapsed(session.startCollapsed);
  }, []);

  const cancelDrag = useCallback(() => {
    const session = sessionRef.current;
    if (!session) return;
    const element = handleRef.current;
    endSession();
    try {
      if (element?.hasPointerCapture(session.pointerId)) {
        element.releasePointerCapture(session.pointerId);
      }
    } catch {
      // Pointer capture may be unavailable in test environments.
    }
    restoreStart(session);
    suppressNextClick();
  }, [endSession, restoreStart, suppressNextClick]);

  useEffect(() => {
    return () => {
      clearHoverTimer();
      detachEscListener();
      if (suppressTimerRef.current !== null) {
        window.clearTimeout(suppressTimerRef.current);
        suppressTimerRef.current = null;
      }
    };
  }, [clearHoverTimer, detachEscListener]);

  const requestCollapse = useCallback(() => {
    ensureFocusNotLost();
    propsRef.current.onSetCollapsed(true);
  }, [ensureFocusNotLost]);

  const requestToggle = useCallback(() => {
    const current = propsRef.current;
    if (current.collapsed) current.onSetCollapsed(false);
    else requestCollapse();
  }, [requestCollapse]);

  const handlePointerEnter = (event: ReactPointerEvent<HTMLDivElement>) => {
    if (event.pointerType === 'touch' || sessionRef.current) return;
    clearHoverTimer();
    hoverTimerRef.current = window.setTimeout(() => {
      hoverTimerRef.current = null;
      setHoverReady(true);
    }, HOVER_INTENT_MS);
  };

  const handlePointerLeave = () => {
    clearHoverTimer();
    if (sessionRef.current) return;
    setHoverReady(false);
  };

  const handlePointerDown = (event: ReactPointerEvent<HTMLDivElement>) => {
    if (event.pointerType === 'mouse' && event.button !== 0) return;
    if (event.isPrimary === false) return;
    const current = propsRef.current;
    clearHoverTimer();
    suppressClickRef.current = false;
    setHoverReady(true);
    const coord = current.edge === 'bottom' ? event.clientY : event.clientX;
    sessionRef.current = {
      pointerId: event.pointerId,
      edge: current.edge,
      panel: current.panel,
      startCoord: coord,
      startSize: current.collapsed ? 0 : current.size,
      startCustomSize: current.customSize,
      startCollapsed: current.collapsed,
      moved: false,
      lastSize: current.collapsed ? 0 : current.size,
      liveCollapsed: current.collapsed,
    };
    setDragging(false);
    try {
      event.currentTarget.setPointerCapture?.(event.pointerId);
    } catch {
      // Pointer capture is best-effort; jsdom and older webviews may omit it.
    }
    const onKeyDown = (keyEvent: KeyboardEvent) => {
      if (keyEvent.key !== 'Escape') return;
      keyEvent.preventDefault();
      keyEvent.stopPropagation();
      cancelDrag();
    };
    escListenerRef.current = onKeyDown;
    window.addEventListener('keydown', onKeyDown, true);
  };

  const handlePointerMove = (event: ReactPointerEvent<HTMLDivElement>) => {
    const session = sessionRef.current;
    if (!session || session.pointerId !== event.pointerId) return;
    const current = propsRef.current;
    const coord = current.edge === 'bottom' ? event.clientY : event.clientX;
    const delta = signedDelta(session, coord);

    if (!session.moved) {
      if (Math.abs(delta) < DRAG_CLICK_THRESHOLD) return;
      session.moved = true;
      setDragging(true);
      setHoverReady(true);
    }

    if (session.startCollapsed) {
      const raw = Math.max(0, delta);
      session.lastSize = raw;
      if (raw > 0) {
        if (session.liveCollapsed) {
          current.onSetCollapsed(false);
          session.liveCollapsed = false;
        }
        current.onPreviewSize(raw, { allowCollapseRange: true });
      } else if (!session.liveCollapsed) {
        current.onSetCollapsed(true);
        session.liveCollapsed = true;
      }
      return;
    }

    const raw = clampPanelSize(session.panel, session.startSize + delta, {
      allowCollapseRange: true,
    });
    session.lastSize = raw;
    current.onPreviewSize(raw, { allowCollapseRange: true });
  };

  const finishPointer = (
    event: ReactPointerEvent<HTMLDivElement>,
    cancelled: boolean,
  ) => {
    const session = sessionRef.current;
    if (!session || session.pointerId !== event.pointerId) return;
    const current = propsRef.current;
    endSession();
    try {
      if (event.currentTarget.hasPointerCapture?.(session.pointerId)) {
        event.currentTarget.releasePointerCapture(session.pointerId);
      }
    } catch {
      // Ignore capture release failures.
    }

    if (cancelled) {
      restoreStart(session);
      return;
    }
    if (!session.moved) {
      // A plain click is handled by onClick so keyboard/assistive click works too.
      return;
    }

    suppressNextClick();
    const raw = session.lastSize;

    if (session.startCollapsed) {
      if (raw >= COLLAPSE_THRESHOLD) {
        current.onCommitSize(clampPanelSize(session.panel, raw));
        current.onSetCollapsed(false);
      } else {
        current.onSetCustomSize(session.startCustomSize);
        current.onSetCollapsed(true);
      }
      return;
    }

    if (raw < COLLAPSE_THRESHOLD) {
      ensureFocusNotLost();
      current.onSetCustomSize(session.startCustomSize);
      current.onSetCollapsed(true);
    } else {
      current.onCommitSize(clampPanelSize(session.panel, raw));
    }
  };

  const handlePointerUp = (event: ReactPointerEvent<HTMLDivElement>) => {
    finishPointer(event, false);
  };

  const handlePointerCancel = (event: ReactPointerEvent<HTMLDivElement>) => {
    finishPointer(event, true);
  };

  const handleLostPointerCapture = (event: ReactPointerEvent<HTMLDivElement>) => {
    const session = sessionRef.current;
    if (!session || session.pointerId !== event.pointerId) return;
    cancelDrag();
  };

  const handleClick = (event: ReactMouseEvent<HTMLDivElement>) => {
    if (suppressClickRef.current) {
      suppressClickRef.current = false;
      event.preventDefault();
      event.stopPropagation();
      return;
    }
    requestToggle();
  };

  const handleKeyDown = (event: ReactKeyboardEvent<HTMLDivElement>) => {
    const current = propsRef.current;
    if (event.key === 'Escape') {
      if (sessionRef.current) {
        event.preventDefault();
        cancelDrag();
      }
      return;
    }
    if (event.key === 'Enter' || event.key === ' ') {
      event.preventDefault();
      if (sessionRef.current) return;
      requestToggle();
      return;
    }
    if (event.key === 'Home' || event.key === 'End') {
      event.preventDefault();
      if (current.collapsed) current.onSetCollapsed(false);
      current.onCommitSize(event.key === 'Home' ? current.min : current.max);
      return;
    }

    let direction = 0;
    if (current.edge === 'left') {
      if (event.key === 'ArrowRight') direction = 1;
      else if (event.key === 'ArrowLeft') direction = -1;
    } else if (current.edge === 'right') {
      if (event.key === 'ArrowLeft') direction = 1;
      else if (event.key === 'ArrowRight') direction = -1;
    } else if (event.key === 'ArrowUp') {
      direction = 1;
    } else if (event.key === 'ArrowDown') {
      direction = -1;
    }
    if (direction === 0) return;
    event.preventDefault();
    if (current.collapsed) {
      if (direction > 0) current.onSetCollapsed(false);
      return;
    }
    const next = clampPanelSize(current.panel, current.size + direction * KEYBOARD_STEP);
    if (next !== current.size) current.onCommitSize(next);
  };

  const className = [
    'edge-handle',
    hoverReady ? 'is-hinted' : '',
    dragging ? 'is-dragging' : '',
    collapsed ? 'is-collapsed' : '',
  ]
    .filter(Boolean)
    .join(' ');

  return (
    <div
      ref={handleRef}
      id={id}
      className={className}
      data-edge={edge}
      data-panel={panel}
      role="separator"
      tabIndex={0}
      aria-label={label}
      aria-orientation={edge === 'bottom' ? 'horizontal' : 'vertical'}
      aria-controls={controlsId}
      aria-expanded={!collapsed}
      aria-valuenow={collapsed ? 0 : Math.round(size)}
      aria-valuemin={min}
      aria-valuemax={max}
      aria-valuetext={collapsed ? '已收起' : `${Math.round(size)} 像素`}
      aria-describedby={tooltipId}
      onPointerEnter={handlePointerEnter}
      onPointerLeave={handlePointerLeave}
      onPointerDown={handlePointerDown}
      onPointerMove={handlePointerMove}
      onPointerUp={handlePointerUp}
      onPointerCancel={handlePointerCancel}
      onLostPointerCapture={handleLostPointerCapture}
      onClick={handleClick}
      onKeyDown={handleKeyDown}
    >
      <span className="edge-handle-glow" aria-hidden="true" />
      <span className="edge-handle-grip" aria-hidden="true">
        {collapsed ? (
          <svg
            viewBox="0 0 16 16"
            width="12"
            height="12"
            fill="none"
            stroke="currentColor"
            strokeWidth="1.8"
            strokeLinecap="round"
            strokeLinejoin="round"
          >
            <path d={ARROW_PATHS[edge]} />
          </svg>
        ) : (
          <span className="edge-grip-dots">
            <i />
            <i />
            <i />
          </span>
        )}
      </span>
      <span className="edge-handle-tooltip" id={tooltipId} role="tooltip">
        {tooltip}
      </span>
    </div>
  );
}
