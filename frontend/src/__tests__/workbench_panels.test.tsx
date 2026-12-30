import { act } from 'react';
import { afterEach, beforeEach, describe, expect, it } from 'vitest';
import { WorkbenchEdgeHandle } from '../components/WorkbenchEdgeHandle';
import { useWorkbenchPanels } from '../hooks/useWorkbenchPanels';
import {
  clampPanelSize,
  defaultPanelSize,
  LEGACY_FILMSTRIP_KEY,
  parseWorkbenchLayout,
  serializeWorkbenchLayout,
  WORKBENCH_IDS,
  WORKBENCH_LIMITS,
  WORKBENCH_STORAGE_KEY,
  type WorkbenchLayoutState,
} from '../lib/workbenchLayout';
import { click, flush, pressKey, render } from './test_utils';

let latest: { current: ReturnType<typeof useWorkbenchPanels> | null } = { current: null };

function WorkbenchHarness() {
  const panels = useWorkbenchPanels();
  latest.current = panels;
  return (
    <div
      className={`app-shell${panels.filmstripCollapsed ? ' is-filmstrip-collapsed' : ''}`}
    >
      <div
        className={`workspace${panels.sidebarCollapsed ? ' is-sidebar-collapsed' : ''}${
          panels.inspectorCollapsed ? ' is-inspector-collapsed' : ''
        }`}
      >
        <div
          id={WORKBENCH_IDS.sidebar}
          className="workbench-pane workbench-pane-sidebar"
          inert={panels.sidebarCollapsed || undefined}
          aria-hidden={panels.sidebarCollapsed || undefined}
        >
          <button id="sidebar-inside" type="button">
            sidebar action
          </button>
        </div>
        <WorkbenchEdgeHandle
          id={WORKBENCH_IDS.sidebarHandle}
          edge="left"
          panel="sidebar"
          controlsId={WORKBENCH_IDS.sidebar}
          collapsed={panels.sidebarCollapsed}
          size={panels.sidebarSize}
          customSize={panels.sidebarWidth}
          min={WORKBENCH_LIMITS.sidebar.min}
          max={WORKBENCH_LIMITS.sidebar.max}
          label="调整左侧栏宽度，点击收起或展开"
          tooltip="左侧栏"
          onPreviewSize={(size, options) => panels.setPanelSize('sidebar', size, options)}
          onCommitSize={(size) => panels.setPanelSize('sidebar', size)}
          onSetCustomSize={(size) =>
            panels.setPanelSize('sidebar', size, { allowCollapseRange: true })
          }
          onSetCollapsed={(collapsed) => panels.setPanelCollapsed('sidebar', collapsed)}
        />

        <div
          id={WORKBENCH_IDS.inspector}
          className="workbench-pane workbench-pane-inspector"
          inert={panels.inspectorCollapsed || undefined}
          aria-hidden={panels.inspectorCollapsed || undefined}
        >
          inspector
        </div>
        <WorkbenchEdgeHandle
          id={WORKBENCH_IDS.inspectorHandle}
          edge="right"
          panel="inspector"
          controlsId={WORKBENCH_IDS.inspector}
          collapsed={panels.inspectorCollapsed}
          size={panels.inspectorSize}
          customSize={panels.inspectorWidth}
          min={WORKBENCH_LIMITS.inspector.min}
          max={WORKBENCH_LIMITS.inspector.max}
          label="调整检查器宽度，点击收起或展开"
          tooltip="检查器"
          onPreviewSize={(size, options) => panels.setPanelSize('inspector', size, options)}
          onCommitSize={(size) => panels.setPanelSize('inspector', size)}
          onSetCustomSize={(size) =>
            panels.setPanelSize('inspector', size, { allowCollapseRange: true })
          }
          onSetCollapsed={(collapsed) => panels.setPanelCollapsed('inspector', collapsed)}
        />
      </div>

      <div className={`filmstrip-region${panels.filmstripCollapsed ? ' is-collapsed' : ''}`}>
        <WorkbenchEdgeHandle
          id={WORKBENCH_IDS.filmstripHandle}
          edge="bottom"
          panel="filmstrip"
          controlsId={WORKBENCH_IDS.filmstrip}
          collapsed={panels.filmstripCollapsed}
          size={panels.filmstripSize}
          customSize={panels.filmstripHeight}
          min={WORKBENCH_LIMITS.filmstrip.min}
          max={WORKBENCH_LIMITS.filmstrip.max}
          label="调整帧序列高度，点击收起或展开"
          tooltip="帧序列"
          onPreviewSize={(size, options) => panels.setPanelSize('filmstrip', size, options)}
          onCommitSize={(size) => panels.setPanelSize('filmstrip', size)}
          onSetCustomSize={(size) =>
            panels.setPanelSize('filmstrip', size, { allowCollapseRange: true })
          }
          onSetCollapsed={(collapsed) => panels.setPanelCollapsed('filmstrip', collapsed)}
        />
        <div
          id={WORKBENCH_IDS.filmstrip}
          className="workbench-pane workbench-pane-filmstrip"
          inert={panels.filmstripCollapsed || undefined}
          aria-hidden={panels.filmstripCollapsed || undefined}
        >
          frames
        </div>
      </div>
    </div>
  );
}

function firePointer(
  target: Element,
  type: string,
  init: {
    clientX?: number;
    clientY?: number;
    pointerId?: number;
    button?: number;
  } = {},
) {
  const EventCtor = (
    typeof window.PointerEvent === 'function' ? window.PointerEvent : window.MouseEvent
  ) as typeof MouseEvent;
  act(() => {
    target.dispatchEvent(
      new EventCtor(type, {
        bubbles: true,
        cancelable: true,
        clientX: init.clientX ?? 0,
        clientY: init.clientY ?? 0,
        button: init.button ?? 0,
        pointerId: init.pointerId ?? 1,
        pointerType: 'mouse',
        isPrimary: true,
      } as PointerEventInit),
    );
  });
}

function handle(id: string): HTMLElement {
  const element = document.getElementById(id);
  if (!element) throw new Error(`missing handle ${id}`);
  return element;
}

function storedLayout(): WorkbenchLayoutState {
  return parseWorkbenchLayout(window.localStorage.getItem(WORKBENCH_STORAGE_KEY), null);
}

beforeEach(() => {
  window.localStorage.clear();
  Object.defineProperty(window, 'innerWidth', {
    configurable: true,
    writable: true,
    value: 1024,
  });
  latest = { current: null };
});

afterEach(() => {
  document.body.innerHTML = '';
  window.localStorage.clear();
  latest = { current: null };
});

describe('workbench layout helpers', () => {
  it('matches the responsive CSS defaults at 1024/1100/1279/1280', () => {
    expect(defaultPanelSize('sidebar', 1024)).toBe(208);
    expect(defaultPanelSize('inspector', 1024)).toBe(306);
    expect(defaultPanelSize('sidebar', 1100)).toBe(208);
    expect(defaultPanelSize('inspector', 1100)).toBe(306);
    expect(defaultPanelSize('sidebar', 1279)).toBe(222);
    expect(defaultPanelSize('inspector', 1279)).toBe(318);
    expect(defaultPanelSize('sidebar', 1280)).toBe(248);
    expect(defaultPanelSize('inspector', 1280)).toBe(334);
    expect(defaultPanelSize('filmstrip', 1280)).toBe(124);
  });

  it('clamps panel sizes and supports drag collapse range', () => {
    expect(clampPanelSize('sidebar', 100)).toBe(180);
    expect(clampPanelSize('sidebar', 500)).toBe(360);
    expect(clampPanelSize('inspector', 250)).toBe(300);
    expect(clampPanelSize('inspector', 900)).toBe(440);
    expect(clampPanelSize('filmstrip', 80)).toBe(120);
    expect(clampPanelSize('filmstrip', 400)).toBe(280);
    expect(clampPanelSize('sidebar', 20, { allowCollapseRange: true })).toBe(20);
    expect(clampPanelSize('sidebar', -50, { allowCollapseRange: true })).toBe(0);
  });

  it('parses valid storage, rejects invalid values and migrates the legacy collapse key', () => {
    const valid: WorkbenchLayoutState = {
      sidebarWidth: 300,
      inspectorWidth: 400,
      filmstripHeight: 180,
      sidebarCollapsed: true,
      inspectorCollapsed: false,
      filmstripCollapsed: true,
    };
    expect(parseWorkbenchLayout(serializeWorkbenchLayout(valid), null)).toEqual(valid);

    const invalid = parseWorkbenchLayout(
      JSON.stringify({
        sidebarWidth: 999,
        inspectorWidth: 'wide',
        filmstripHeight: 40,
        sidebarCollapsed: 'yes',
        inspectorCollapsed: true,
        filmstripCollapsed: 1,
      }),
      null,
    );
    expect(invalid).toEqual({
      sidebarWidth: null,
      inspectorWidth: null,
      filmstripHeight: null,
      sidebarCollapsed: false,
      inspectorCollapsed: true,
      filmstripCollapsed: false,
    });

    expect(parseWorkbenchLayout('{broken', null)).toEqual({ ...invalid, inspectorCollapsed: false });
    expect(parseWorkbenchLayout(null, '1').filmstripCollapsed).toBe(true);
    expect(parseWorkbenchLayout('{broken', '1').filmstripCollapsed).toBe(true);
    expect(
      parseWorkbenchLayout(JSON.stringify({ filmstripCollapsed: false }), '1')
        .filmstripCollapsed,
    ).toBe(false);
  });
});

describe('workbench panels hook and edge handles', () => {
  it('exposes accessible defaults and keyboard resize/min/max/collapse controls', () => {
    const { unmount } = render(<WorkbenchHarness />);
    const sidebar = handle(WORKBENCH_IDS.sidebarHandle);
    const inspector = handle(WORKBENCH_IDS.inspectorHandle);
    const filmstrip = handle(WORKBENCH_IDS.filmstripHandle);

    expect(sidebar.getAttribute('role')).toBe('separator');
    expect(sidebar.tabIndex).toBe(0);
    expect(sidebar.getAttribute('aria-orientation')).toBe('vertical');
    expect(sidebar.getAttribute('aria-controls')).toBe(WORKBENCH_IDS.sidebar);
    expect(sidebar.getAttribute('aria-expanded')).toBe('true');
    expect(sidebar.getAttribute('aria-valuenow')).toBe('208');
    expect(sidebar.getAttribute('aria-valuemin')).toBe('180');
    expect(sidebar.getAttribute('aria-valuemax')).toBe('360');
    expect(sidebar.getAttribute('aria-label')).toContain('左侧栏');

    expect(inspector.getAttribute('aria-valuenow')).toBe('306');
    expect(inspector.getAttribute('aria-valuemin')).toBe('300');
    expect(inspector.getAttribute('aria-valuemax')).toBe('440');
    expect(filmstrip.getAttribute('aria-orientation')).toBe('horizontal');
    expect(filmstrip.getAttribute('aria-valuenow')).toBe('124');
    expect(filmstrip.getAttribute('aria-valuemin')).toBe('120');
    expect(filmstrip.getAttribute('aria-valuemax')).toBe('280');

    sidebar.focus();
    pressKey('ArrowRight', sidebar);
    expect(sidebar.getAttribute('aria-valuenow')).toBe('216');
    pressKey('Home', sidebar);
    expect(sidebar.getAttribute('aria-valuenow')).toBe('180');
    pressKey('End', sidebar);
    expect(sidebar.getAttribute('aria-valuenow')).toBe('360');

    pressKey('Enter', sidebar);
    expect(sidebar.getAttribute('aria-expanded')).toBe('false');
    expect(sidebar.getAttribute('aria-valuenow')).toBe('0');
    const sidebarPane = document.getElementById(WORKBENCH_IDS.sidebar)!;
    expect(sidebarPane.hasAttribute('inert')).toBe(true);
    expect(sidebarPane.getAttribute('aria-hidden')).toBe('true');

    pressKey('ArrowRight', sidebar);
    expect(sidebar.getAttribute('aria-expanded')).toBe('true');
    expect(sidebar.getAttribute('aria-valuenow')).toBe('360');

    inspector.focus();
    pressKey('ArrowLeft', inspector);
    expect(inspector.getAttribute('aria-valuenow')).toBe('314');
    pressKey('ArrowRight', inspector);
    expect(inspector.getAttribute('aria-valuenow')).toBe('306');
    pressKey('End', inspector);
    expect(inspector.getAttribute('aria-valuenow')).toBe('440');
    pressKey(' ', inspector);
    expect(inspector.getAttribute('aria-expanded')).toBe('false');

    filmstrip.focus();
    pressKey('ArrowUp', filmstrip);
    expect(filmstrip.getAttribute('aria-valuenow')).toBe('132');
    pressKey('ArrowUp', filmstrip);
    expect(filmstrip.getAttribute('aria-valuenow')).toBe('140');
    pressKey('Home', filmstrip);
    expect(filmstrip.getAttribute('aria-valuenow')).toBe('120');
    unmount();
  });

  it('toggles on click, restores focus to the handle and persists state', async () => {
    const { unmount } = render(<WorkbenchHarness />);
    const sidebar = handle(WORKBENCH_IDS.sidebarHandle);
    const inside = document.getElementById('sidebar-inside') as HTMLButtonElement;
    inside.focus();
    click(sidebar);
    expect(sidebar.getAttribute('aria-expanded')).toBe('false');
    expect(document.activeElement).toBe(sidebar);
    expect(storedLayout().sidebarCollapsed).toBe(true);

    click(sidebar);
    expect(sidebar.getAttribute('aria-expanded')).toBe('true');
    expect(sidebar.getAttribute('aria-valuenow')).toBe('208');

    act(() => {
      latest.current!.setPanelSize('sidebar', 300);
      latest.current!.setPanelSize('inspector', 380);
      latest.current!.setPanelSize('filmstrip', 170);
    });
    await flush();
    expect(storedLayout().sidebarWidth).toBe(300);
    expect(storedLayout().inspectorWidth).toBe(380);
    expect(storedLayout().filmstripHeight).toBe(170);
    unmount();

    const second = render(<WorkbenchHarness />);
    expect(handle(WORKBENCH_IDS.sidebarHandle).getAttribute('aria-valuenow')).toBe('300');
    expect(handle(WORKBENCH_IDS.inspectorHandle).getAttribute('aria-valuenow')).toBe('380');
    expect(handle(WORKBENCH_IDS.filmstripHandle).getAttribute('aria-valuenow')).toBe('170');
    second.unmount();
  });

  it('migrates the legacy filmstrip collapsed key on first load', () => {
    window.localStorage.setItem(LEGACY_FILMSTRIP_KEY, '1');
    const { unmount } = render(<WorkbenchHarness />);
    const filmstrip = handle(WORKBENCH_IDS.filmstripHandle);
    expect(filmstrip.getAttribute('aria-expanded')).toBe('false');
    expect(filmstrip.getAttribute('aria-valuenow')).toBe('0');
    expect(storedLayout().filmstripCollapsed).toBe(true);
    unmount();
  });

  it('drags to resize with clamping, persists on release and cancels with Escape', async () => {
    const { unmount } = render(<WorkbenchHarness />);
    const sidebar = handle(WORKBENCH_IDS.sidebarHandle);

    firePointer(sidebar, 'pointerdown', { clientX: 200, pointerId: 1 });
    firePointer(sidebar, 'pointermove', { clientX: 260, pointerId: 1 });
    expect(sidebar.getAttribute('aria-valuenow')).toBe('268');
    firePointer(sidebar, 'pointerup', { clientX: 260, pointerId: 1 });
    await flush();
    expect(storedLayout().sidebarWidth).toBe(268);
    expect(sidebar.getAttribute('aria-expanded')).toBe('true');

    firePointer(sidebar, 'pointerdown', { clientX: 268, pointerId: 2 });
    firePointer(sidebar, 'pointermove', { clientX: 900, pointerId: 2 });
    expect(sidebar.getAttribute('aria-valuenow')).toBe('360');
    firePointer(sidebar, 'pointerup', { clientX: 900, pointerId: 2 });
    await flush();
    expect(storedLayout().sidebarWidth).toBe(360);

    firePointer(sidebar, 'pointerdown', { clientX: 360, pointerId: 3 });
    firePointer(sidebar, 'pointermove', { clientX: 300, pointerId: 3 });
    expect(sidebar.getAttribute('aria-valuenow')).toBe('300');
    pressKey('Escape', document.body);
    expect(sidebar.getAttribute('aria-valuenow')).toBe('360');
    firePointer(sidebar, 'pointerup', { clientX: 300, pointerId: 3 });
    await flush();
    expect(storedLayout().sidebarWidth).toBe(360);
    unmount();
  });

  it('collapses below the threshold on drag release, keeps last size and drags open from collapsed', async () => {
    const { unmount } = render(<WorkbenchHarness />);
    const sidebar = handle(WORKBENCH_IDS.sidebarHandle);
    act(() => latest.current!.setPanelSize('sidebar', 300));
    await flush();

    firePointer(sidebar, 'pointerdown', { clientX: 300, pointerId: 1 });
    firePointer(sidebar, 'pointermove', { clientX: 20, pointerId: 1 });
    expect(sidebar.getAttribute('aria-valuenow')).toBe('20');
    firePointer(sidebar, 'pointerup', { clientX: 20, pointerId: 1 });
    await flush();
    expect(sidebar.getAttribute('aria-expanded')).toBe('false');
    expect(sidebar.getAttribute('aria-valuenow')).toBe('0');
    expect(storedLayout().sidebarCollapsed).toBe(true);
    expect(storedLayout().sidebarWidth).toBe(300);

    // Expand restores the size saved before the collapsing drag.
    click(sidebar);
    expect(sidebar.getAttribute('aria-expanded')).toBe('true');
    expect(sidebar.getAttribute('aria-valuenow')).toBe('300');
    click(sidebar);
    expect(sidebar.getAttribute('aria-expanded')).toBe('false');

    // Drag open from collapsed: real-time preview, commit on release.
    firePointer(sidebar, 'pointerdown', { clientX: 0, pointerId: 2 });
    firePointer(sidebar, 'pointermove', { clientX: 240, pointerId: 2 });
    expect(sidebar.getAttribute('aria-expanded')).toBe('true');
    expect(sidebar.getAttribute('aria-valuenow')).toBe('240');
    firePointer(sidebar, 'pointerup', { clientX: 240, pointerId: 2 });
    await flush();
    expect(sidebar.getAttribute('aria-expanded')).toBe('true');
    expect(storedLayout().sidebarWidth).toBe(240);

    // Failed expansion below the threshold returns to collapsed with remembered size.
    click(sidebar);
    expect(sidebar.getAttribute('aria-expanded')).toBe('false');
    firePointer(sidebar, 'pointerdown', { clientX: 0, pointerId: 3 });
    firePointer(sidebar, 'pointermove', { clientX: 30, pointerId: 3 });
    expect(sidebar.getAttribute('aria-expanded')).toBe('true');
    firePointer(sidebar, 'pointerup', { clientX: 30, pointerId: 3 });
    await flush();
    expect(sidebar.getAttribute('aria-expanded')).toBe('false');
    expect(storedLayout().sidebarWidth).toBe(240);
    unmount();
  });

  it('resizes the inspector and filmstrip in their expand directions', async () => {
    const { unmount } = render(<WorkbenchHarness />);
    const inspector = handle(WORKBENCH_IDS.inspectorHandle);
    const filmstrip = handle(WORKBENCH_IDS.filmstripHandle);

    firePointer(inspector, 'pointerdown', { clientX: 700, pointerId: 1 });
    firePointer(inspector, 'pointermove', { clientX: 640, pointerId: 1 });
    expect(inspector.getAttribute('aria-valuenow')).toBe('366');
    firePointer(inspector, 'pointerup', { clientX: 640, pointerId: 1 });
    await flush();
    expect(storedLayout().inspectorWidth).toBe(366);

    firePointer(filmstrip, 'pointerdown', { clientY: 500, pointerId: 2 });
    firePointer(filmstrip, 'pointermove', { clientY: 440, pointerId: 2 });
    expect(filmstrip.getAttribute('aria-valuenow')).toBe('184');
    firePointer(filmstrip, 'pointerup', { clientY: 440, pointerId: 2 });
    await flush();
    expect(storedLayout().filmstripHeight).toBe(184);

    firePointer(filmstrip, 'pointerdown', { clientY: 500, pointerId: 3 });
    firePointer(filmstrip, 'pointermove', { clientY: 900, pointerId: 3 });
    expect(filmstrip.getAttribute('aria-valuenow')).toBe('0');
    firePointer(filmstrip, 'pointerup', { clientY: 900, pointerId: 3 });
    await flush();
    expect(filmstrip.getAttribute('aria-expanded')).toBe('false');
    expect(storedLayout().filmstripCollapsed).toBe(true);
    unmount();
  });
});
