import { act } from 'react';
import { afterEach, describe, expect, it, vi } from 'vitest';
import { Toolbar } from '../components/Toolbar';
import { click, render } from './test_utils';

function toolbarProps() {
  return {
    hasFrame: true,
    vertebra: 'L3' as const,
    onSelectVertebra: vi.fn(),
    templateSet: new Set<string>(),
    recordedSet: new Set<string>(),
    candidateActive: false,
    candidateVertebra: null,
    templateDraft: null,
    hasTemplate: true,
    canSaveTemplate: false,
    canToggleArcLong: false,
    canSaveDraft: false,
    canConfirm: false,
    canDelete: false,
    canMissing: true,
    canFlip: false,
    busy: null,
    onPlaceTemplate: vi.fn(),
    onNewTemplate: vi.fn(),
    onSaveTemplate: vi.fn(),
    onCancelDraft: vi.fn(),
    onToggleArcLong: vi.fn(),
    onCancelCandidate: vi.fn(),
    onFlip: vi.fn(),
    invert: false,
    overlay: true,
    crosshair: false,
    onionSkin: false,
    labelMode: 'full' as const,
    imageMode: 'enhanced' as const,
    onToggleInvert: vi.fn(),
    onToggleOverlay: vi.fn(),
    onToggleCrosshair: vi.fn(),
    onToggleOnionSkin: vi.fn(),
    onLabelModeChange: vi.fn(),
    onImageModeChange: vi.fn(),
    zoom: 1,
    onZoomIn: vi.fn(),
    onZoomOut: vi.fn(),
    onFit: vi.fn(),
    onActualSize: vi.fn(),
    onSaveDraft: vi.fn(),
    onConfirm: vi.fn(),
    onDelete: vi.fn(),
    onMissing: vi.fn(),
  };
}

function mockMetrics(
  element: HTMLElement,
  metrics: { clientWidth: number; scrollWidth: number; scrollLeft?: number },
) {
  Object.defineProperty(element, 'clientWidth', {
    configurable: true,
    value: metrics.clientWidth,
  });
  Object.defineProperty(element, 'scrollWidth', {
    configurable: true,
    value: metrics.scrollWidth,
  });
  element.scrollLeft = metrics.scrollLeft ?? 0;
}

function syncLayout() {
  act(() => {
    window.dispatchEvent(new Event('resize'));
  });
}

function dispatchWheel(element: HTMLElement, init: WheelEventInit) {
  const event = new WheelEvent('wheel', {
    bubbles: true,
    cancelable: true,
    ...init,
  });
  act(() => {
    element.dispatchEvent(event);
  });
  return event;
}

afterEach(() => {
  document.body.innerHTML = '';
  vi.restoreAllMocks();
});

describe('Toolbar center horizontal scrolling', () => {
  it('turns vertical wheel input into horizontal scroll only when overflowing', () => {
    const { unmount } = render(<Toolbar {...toolbarProps()} />);
    const scroller = document.querySelector<HTMLElement>('.toolbar-center-scroll')!;
    mockMetrics(scroller, { clientWidth: 400, scrollWidth: 800 });

    const event = dispatchWheel(scroller, { deltaY: 120 });

    expect(event.defaultPrevented).toBe(true);
    expect(scroller.scrollLeft).toBe(120);
    unmount();
  });

  it('does not block wheel input or scroll when content fits', () => {
    const { unmount } = render(<Toolbar {...toolbarProps()} />);
    const scroller = document.querySelector<HTMLElement>('.toolbar-center-scroll')!;
    mockMetrics(scroller, { clientWidth: 600, scrollWidth: 600 });

    const event = dispatchWheel(scroller, { deltaY: 120 });

    expect(event.defaultPrevented).toBe(false);
    expect(scroller.scrollLeft).toBe(0);
    unmount();
  });

  it('does not hijack ctrl+wheel zoom gestures', () => {
    const { unmount } = render(<Toolbar {...toolbarProps()} />);
    const scroller = document.querySelector<HTMLElement>('.toolbar-center-scroll')!;
    mockMetrics(scroller, { clientWidth: 400, scrollWidth: 800 });

    const event = dispatchWheel(scroller, { deltaY: 120, ctrlKey: true });

    expect(event.defaultPrevented).toBe(false);
    expect(scroller.scrollLeft).toBe(0);
    unmount();
  });

  it('supports horizontal deltas, shift+wheel and deltaMode unit conversion', () => {
    const { unmount } = render(<Toolbar {...toolbarProps()} />);
    const scroller = document.querySelector<HTMLElement>('.toolbar-center-scroll')!;
    mockMetrics(scroller, { clientWidth: 400, scrollWidth: 1200 });

    const horizontal = dispatchWheel(scroller, { deltaX: 60 });
    expect(horizontal.defaultPrevented).toBe(true);
    expect(scroller.scrollLeft).toBe(60);

    const shifted = dispatchWheel(scroller, { deltaY: 40, shiftKey: true });
    expect(shifted.defaultPrevented).toBe(true);
    expect(scroller.scrollLeft).toBe(100);

    scroller.scrollLeft = 0;
    const lineMode = dispatchWheel(scroller, { deltaY: 3, deltaMode: 1 });
    expect(lineMode.defaultPrevented).toBe(true);
    expect(scroller.scrollLeft).toBe(48);

    scroller.scrollLeft = 0;
    const pageMode = dispatchWheel(scroller, { deltaY: 1, deltaMode: 2 });
    expect(pageMode.defaultPrevented).toBe(true);
    expect(scroller.scrollLeft).toBe(400);
    unmount();
  });

  it('shows directional arrow buttons only when that direction can scroll', () => {
    const { unmount } = render(<Toolbar {...toolbarProps()} />);
    const center = document.querySelector<HTMLElement>('.toolbar-center-zone')!;
    const scroller = document.querySelector<HTMLElement>('.toolbar-center-scroll')!;
    mockMetrics(scroller, { clientWidth: 400, scrollWidth: 800, scrollLeft: 0 });
    syncLayout();

    expect(center.querySelector('button[aria-label="向左滚动工具栏"]')).toBeNull();
    const rightButton = () =>
      center.querySelector<HTMLButtonElement>('button[aria-label="向右滚动工具栏"]');
    expect(rightButton()?.getAttribute('title')).toBeTruthy();

    click(rightButton());
    expect(scroller.scrollLeft).toBe(160);
    expect(center.querySelector('button[aria-label="向左滚动工具栏"]')).not.toBeNull();

    click(rightButton());
    expect(scroller.scrollLeft).toBe(320);
    click(rightButton());
    expect(scroller.scrollLeft).toBe(400);
    expect(rightButton()).toBeNull();

    click(center.querySelector('button[aria-label="向左滚动工具栏"]'));
    expect(scroller.scrollLeft).toBe(240);

    act(() => {
      scroller.scrollLeft = 0;
      scroller.dispatchEvent(new Event('scroll'));
    });
    expect(center.querySelector('button[aria-label="向左滚动工具栏"]')).toBeNull();
    expect(rightButton()).not.toBeNull();
    unmount();
  });

  it('requests smooth scrolling for arrow clicks when supported', () => {
    const { unmount } = render(<Toolbar {...toolbarProps()} />);
    const center = document.querySelector<HTMLElement>('.toolbar-center-zone')!;
    const scroller = document.querySelector<HTMLElement>('.toolbar-center-scroll')!;
    const scrollBy = vi.fn();
    Object.defineProperty(scroller, 'scrollBy', {
      configurable: true,
      value: scrollBy,
    });
    mockMetrics(scroller, { clientWidth: 400, scrollWidth: 800, scrollLeft: 0 });
    syncLayout();

    click(center.querySelector('button[aria-label="向右滚动工具栏"]'));

    expect(scrollBy).toHaveBeenCalledWith({ left: 160, behavior: 'smooth' });
    unmount();
  });
});
