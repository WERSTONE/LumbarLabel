import { useCallback, useEffect, useMemo, useState } from 'react';
import {
  clampPanelSize,
  DEFAULT_WORKBENCH_LAYOUT,
  defaultPanelSize,
  LEGACY_FILMSTRIP_KEY,
  parseWorkbenchLayout,
  serializeWorkbenchLayout,
  WORKBENCH_STORAGE_KEY,
  type WorkbenchLayoutState,
  type WorkbenchPanel,
} from '../lib/workbenchLayout';

export interface WorkbenchSizeOptions {
  /** During an active drag allow values below the minimum so the collapse threshold can be reached. */
  allowCollapseRange?: boolean;
}

export interface UseWorkbenchPanelsOptions {
  storageKey?: string;
  legacyKey?: string;
}

export function useWorkbenchPanels(options: UseWorkbenchPanelsOptions = {}) {
  const storageKey = options.storageKey ?? WORKBENCH_STORAGE_KEY;
  const legacyKey = options.legacyKey ?? LEGACY_FILMSTRIP_KEY;

  const [layout, setLayout] = useState<WorkbenchLayoutState>(() => {
    if (typeof window === 'undefined') return { ...DEFAULT_WORKBENCH_LAYOUT };
    try {
      const storage = window.localStorage;
      return parseWorkbenchLayout(
        storage.getItem(storageKey),
        storage.getItem(legacyKey),
      );
    } catch {
      return { ...DEFAULT_WORKBENCH_LAYOUT };
    }
  });

  const [viewportWidth, setViewportWidth] = useState(() => {
    if (typeof window === 'undefined') return 1280;
    return window.innerWidth > 0 ? window.innerWidth : 1280;
  });

  useEffect(() => {
    const onResize = () => {
      const width = window.innerWidth > 0 ? window.innerWidth : 1280;
      setViewportWidth((previous) => (previous === width ? previous : width));
    };
    window.addEventListener('resize', onResize);
    return () => window.removeEventListener('resize', onResize);
  }, []);

  useEffect(() => {
    try {
      window.localStorage.setItem(storageKey, serializeWorkbenchLayout(layout));
    } catch {
      // Storage can be unavailable in restricted webviews; layout still works.
    }
  }, [layout, storageKey]);

  const setPanelSize = useCallback(
    (
      panel: WorkbenchPanel,
      size: number | null,
      sizeOptions?: WorkbenchSizeOptions,
    ) => {
      setLayout((previous) => {
        let next: number | null;
        if (size === null || !Number.isFinite(size)) {
          next = null;
        } else {
          next = clampPanelSize(panel, size, sizeOptions);
        }
        if (panel === 'sidebar') {
          if (previous.sidebarWidth === next) return previous;
          return { ...previous, sidebarWidth: next };
        }
        if (panel === 'inspector') {
          if (previous.inspectorWidth === next) return previous;
          return { ...previous, inspectorWidth: next };
        }
        if (previous.filmstripHeight === next) return previous;
        return { ...previous, filmstripHeight: next };
      });
    },
    [],
  );

  const setPanelCollapsed = useCallback(
    (panel: WorkbenchPanel, collapsed: boolean) => {
      setLayout((previous) => {
        if (panel === 'sidebar') {
          if (previous.sidebarCollapsed === collapsed) return previous;
          return { ...previous, sidebarCollapsed: collapsed };
        }
        if (panel === 'inspector') {
          if (previous.inspectorCollapsed === collapsed) return previous;
          return { ...previous, inspectorCollapsed: collapsed };
        }
        if (previous.filmstripCollapsed === collapsed) return previous;
        return { ...previous, filmstripCollapsed: collapsed };
      });
    },
    [],
  );

  const togglePanel = useCallback((panel: WorkbenchPanel) => {
    setLayout((previous) => {
      if (panel === 'sidebar') {
        return { ...previous, sidebarCollapsed: !previous.sidebarCollapsed };
      }
      if (panel === 'inspector') {
        return { ...previous, inspectorCollapsed: !previous.inspectorCollapsed };
      }
      return { ...previous, filmstripCollapsed: !previous.filmstripCollapsed };
    });
  }, []);

  const collapsePanel = useCallback(
    (panel: WorkbenchPanel) => setPanelCollapsed(panel, true),
    [setPanelCollapsed],
  );
  const expandPanel = useCallback(
    (panel: WorkbenchPanel) => setPanelCollapsed(panel, false),
    [setPanelCollapsed],
  );

  const setSidebarWidth = useCallback(
    (size: number | null) => setPanelSize('sidebar', size),
    [setPanelSize],
  );
  const setInspectorWidth = useCallback(
    (size: number | null) => setPanelSize('inspector', size),
    [setPanelSize],
  );
  const setFilmstripHeight = useCallback(
    (size: number | null) => setPanelSize('filmstrip', size),
    [setPanelSize],
  );
  const toggleSidebar = useCallback(() => togglePanel('sidebar'), [togglePanel]);
  const toggleInspector = useCallback(() => togglePanel('inspector'), [togglePanel]);
  const toggleFilmstrip = useCallback(() => togglePanel('filmstrip'), [togglePanel]);

  const sizes = useMemo(
    () => ({
      sidebarSize: layout.sidebarWidth ?? defaultPanelSize('sidebar', viewportWidth),
      inspectorSize: layout.inspectorWidth ?? defaultPanelSize('inspector', viewportWidth),
      filmstripSize: layout.filmstripHeight ?? defaultPanelSize('filmstrip', viewportWidth),
    }),
    [layout, viewportWidth],
  );

  return {
    ...layout,
    ...sizes,
    viewportWidth,
    setPanelSize,
    setPanelCollapsed,
    togglePanel,
    collapsePanel,
    expandPanel,
    setSidebarWidth,
    setInspectorWidth,
    setFilmstripHeight,
    toggleSidebar,
    toggleInspector,
    toggleFilmstrip,
  };
}

export type WorkbenchPanelsApi = ReturnType<typeof useWorkbenchPanels>;
