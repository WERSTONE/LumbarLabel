import { act } from 'react';
import { afterEach, describe, expect, it, vi } from 'vitest';
import type { FrameInfo } from '../api/types';
import { Filmstrip } from '../components/Filmstrip';
import { render } from './test_utils';

function makeFrames(count: number): FrameInfo[] {
  return Array.from({ length: count }, (_, index) => ({
    name: `f${index + 1}.jpg`,
    stem: `f${index + 1}`,
    status: index % 2 === 0 ? 'confirmed' : 'none',
  }));
}

function setupWheel(clientWidth = 300, scrollWidth = 2000) {
  const { unmount } = render(
    <Filmstrip
      subject="0001"
      series="high"
      frames={makeFrames(60)}
      currentFrame={null}
      context={null}
      onSelectFrame={vi.fn()}
    />,
  );
  const scroll = document.querySelector<HTMLElement>('.film-scroll')!;
  Object.defineProperty(scroll, 'clientWidth', {
    configurable: true,
    value: clientWidth,
  });
  Object.defineProperty(scroll, 'scrollWidth', {
    configurable: true,
    value: scrollWidth,
  });
  const dispatch = (init: WheelEventInit) => {
    const event = new WheelEvent('wheel', {
      bubbles: true,
      cancelable: true,
      ...init,
    });
    act(() => {
      scroll.dispatchEvent(event);
    });
    return event;
  };
  return { scroll, dispatch, unmount };
}

afterEach(() => {
  vi.unstubAllGlobals();
  document.body.innerHTML = '';
});

describe('Filmstrip wheel scrolling', () => {
  it('converts vertical wheel input into horizontal scroll', () => {
    const { scroll, dispatch, unmount } = setupWheel();
    const event = dispatch({ deltaY: 120 });
    expect(scroll.scrollLeft).toBe(120);
    expect(event.defaultPrevented).toBe(true);
    unmount();
  });

  it('honors horizontal trackpad deltaX without double movement', () => {
    const { scroll, dispatch, unmount } = setupWheel();
    scroll.scrollLeft = 50;
    const event = dispatch({ deltaX: 60 });
    expect(scroll.scrollLeft).toBe(110);
    expect(event.defaultPrevented).toBe(true);
    unmount();
  });

  it('ignores ctrl+wheel pinch gestures', () => {
    const { scroll, dispatch, unmount } = setupWheel();
    const event = dispatch({ deltaY: 120, ctrlKey: true });
    expect(scroll.scrollLeft).toBe(0);
    expect(event.defaultPrevented).toBe(false);
    unmount();
  });

  it('does not hijack wheel input without horizontal overflow', () => {
    const { scroll, dispatch, unmount } = setupWheel(600, 600);
    const event = dispatch({ deltaY: 120 });
    expect(scroll.scrollLeft).toBe(0);
    expect(event.defaultPrevented).toBe(false);
    unmount();
  });

  it('normalizes line-mode deltas and clamps at the left edge', () => {
    const { scroll, dispatch, unmount } = setupWheel();
    const lineEvent = dispatch({ deltaY: 3, deltaMode: 1 });
    expect(scroll.scrollLeft).toBe(48);
    expect(lineEvent.defaultPrevented).toBe(true);

    const backEvent = dispatch({ deltaY: -120 });
    expect(scroll.scrollLeft).toBe(0);
    expect(backEvent.defaultPrevented).toBe(true);
    unmount();
  });

  it('clamps at the right edge', () => {
    const { scroll, dispatch, unmount } = setupWheel(300, 500);
    scroll.scrollLeft = 190;
    const event = dispatch({ deltaY: 120 });
    expect(scroll.scrollLeft).toBe(200);
    expect(event.defaultPrevented).toBe(true);
    unmount();
  });

  it('updates the virtual window after wheel scrolling', () => {
    const { dispatch, unmount } = setupWheel(330, 2000);
    expect(document.querySelector('[data-frame="f1.jpg"]')).not.toBeNull();
    dispatch({ deltaY: 74 * 30 });
    expect(document.querySelector('[data-frame="f1.jpg"]')).toBeNull();
    expect(document.querySelector('[data-frame="f31.jpg"]')).not.toBeNull();
    unmount();
  });
});
