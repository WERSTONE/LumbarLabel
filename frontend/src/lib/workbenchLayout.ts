export type WorkbenchPanel = 'sidebar' | 'inspector' | 'filmstrip';
export type WorkbenchEdge = 'left' | 'right' | 'bottom';

export interface WorkbenchPanelLimits {
  min: number;
  max: number;
}

export const WORKBENCH_LIMITS: Record<WorkbenchPanel, WorkbenchPanelLimits> = {
  sidebar: { min: 180, max: 360 },
  inspector: { min: 300, max: 440 },
  filmstrip: { min: 120, max: 280 },
};

export const COLLAPSE_THRESHOLD = 64;
export const DRAG_CLICK_THRESHOLD = 4;
export const KEYBOARD_STEP = 8;
export const DEFAULT_FILMSTRIP_HEIGHT = 124;

export const WORKBENCH_STORAGE_KEY = 'lumbarlabel.workbenchLayout.v1';
export const LEGACY_FILMSTRIP_KEY = 'lumbarlabel.filmstripCollapsed';

export const WORKBENCH_IDS = {
  sidebar: 'workbench-sidebar',
  inspector: 'workbench-inspector',
  filmstrip: 'workbench-filmstrip',
  sidebarHandle: 'workbench-handle-sidebar',
  inspectorHandle: 'workbench-handle-inspector',
  filmstripHandle: 'workbench-handle-filmstrip',
} as const;

export interface WorkbenchLayoutState {
  /** Explicit user width/height in px; null means follow the responsive CSS default. */
  sidebarWidth: number | null;
  inspectorWidth: number | null;
  filmstripHeight: number | null;
  sidebarCollapsed: boolean;
  inspectorCollapsed: boolean;
  filmstripCollapsed: boolean;
}

export const DEFAULT_WORKBENCH_LAYOUT: WorkbenchLayoutState = {
  sidebarWidth: null,
  inspectorWidth: null,
  filmstripHeight: null,
  sidebarCollapsed: false,
  inspectorCollapsed: false,
  filmstripCollapsed: false,
};

/**
 * Matches the CSS defaults in base.css / responsive.css so keyboard and ARIA
 * readouts agree with the rendered layout before the user resizes a panel.
 */
export function defaultPanelSize(panel: WorkbenchPanel, viewportWidth: number): number {
  if (panel === 'sidebar') {
    if (viewportWidth <= 1100) return 208;
    if (viewportWidth <= 1279) return 222;
    return 248;
  }
  if (panel === 'inspector') {
    if (viewportWidth <= 1100) return 306;
    if (viewportWidth <= 1279) return 318;
    return 334;
  }
  return DEFAULT_FILMSTRIP_HEIGHT;
}

export function effectivePanelSize(
  panel: WorkbenchPanel,
  layout: WorkbenchLayoutState,
  viewportWidth: number,
): number {
  if (panel === 'sidebar') return layout.sidebarWidth ?? defaultPanelSize(panel, viewportWidth);
  if (panel === 'inspector') return layout.inspectorWidth ?? defaultPanelSize(panel, viewportWidth);
  return layout.filmstripHeight ?? defaultPanelSize(panel, viewportWidth);
}

export function clampPanelSize(
  panel: WorkbenchPanel,
  size: number,
  options?: { allowCollapseRange?: boolean },
): number {
  const { min, max } = WORKBENCH_LIMITS[panel];
  const lower = options?.allowCollapseRange ? 0 : min;
  if (!Number.isFinite(size)) return lower;
  return Math.min(max, Math.max(lower, size));
}

export function sanitizeStoredPanelSize(panel: WorkbenchPanel, value: unknown): number | null {
  if (typeof value !== 'number' || !Number.isFinite(value)) return null;
  const { min, max } = WORKBENCH_LIMITS[panel];
  if (value < min || value > max) return null;
  return value;
}

function isRecord(value: unknown): value is Record<string, unknown> {
  return typeof value === 'object' && value !== null && !Array.isArray(value);
}

export function parseWorkbenchLayout(
  raw: string | null,
  legacyFilmstripCollapsed?: string | null,
): WorkbenchLayoutState {
  const legacyCollapsed = legacyFilmstripCollapsed === '1';
  const next: WorkbenchLayoutState = { ...DEFAULT_WORKBENCH_LAYOUT };

  if (raw) {
    let parsed: unknown = null;
    try {
      parsed = JSON.parse(raw);
    } catch {
      parsed = null;
    }
    if (isRecord(parsed)) {
      next.sidebarWidth = sanitizeStoredPanelSize('sidebar', parsed.sidebarWidth);
      next.inspectorWidth = sanitizeStoredPanelSize('inspector', parsed.inspectorWidth);
      next.filmstripHeight = sanitizeStoredPanelSize('filmstrip', parsed.filmstripHeight);
      next.sidebarCollapsed = parsed.sidebarCollapsed === true;
      next.inspectorCollapsed = parsed.inspectorCollapsed === true;
      next.filmstripCollapsed =
        parsed.filmstripCollapsed === undefined
          ? legacyCollapsed
          : parsed.filmstripCollapsed === true;
      return next;
    }
  }

  next.filmstripCollapsed = legacyCollapsed;
  return next;
}

export function serializeWorkbenchLayout(layout: WorkbenchLayoutState): string {
  return JSON.stringify({
    sidebarWidth: layout.sidebarWidth,
    inspectorWidth: layout.inspectorWidth,
    filmstripHeight: layout.filmstripHeight,
    sidebarCollapsed: layout.sidebarCollapsed,
    inspectorCollapsed: layout.inspectorCollapsed,
    filmstripCollapsed: layout.filmstripCollapsed,
  });
}
