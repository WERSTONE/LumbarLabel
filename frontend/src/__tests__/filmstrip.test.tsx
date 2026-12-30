import { act, useState } from 'react';
import { afterEach, describe, expect, it, vi } from 'vitest';
import type { FrameInfo } from '../api/types';
import { Filmstrip } from '../components/Filmstrip';
import { computeFilmstripPrefetchIndices } from '../lib/filmstripVirtual';
import { flush, render } from './test_utils';

const STEP = 74;

function makeFrames(count: number): FrameInfo[] {
  return Array.from({ length: count }, (_, index) => ({
    name: `f${index + 1}.jpg`,
    stem: `f${index + 1}`,
    status: index % 2 === 0 ? 'confirmed' : 'none',
  }));
}

afterEach(() => {
  vi.unstubAllGlobals();
  document.body.innerHTML = '';
});

describe('Filmstrip virtualization', () => {
  it('renders only a small window of cells for a 300-frame strip', () => {
    const frames = makeFrames(300);
    const { unmount } = render(
      <Filmstrip
        subject="0001"
        series="high"
        frames={frames}
        currentFrame={null}
        context={null}
        onSelectFrame={vi.fn()}
      />,
    );
    const cells = document.querySelectorAll('.film-cell-wrap');
    expect(cells.length).toBeGreaterThan(0);
    expect(cells.length).toBeLessThan(60);
    expect(cells.length).toBeLessThan(frames.length);
    expect(document.querySelector('[data-frame="f1.jpg"]')).not.toBeNull();
    expect(document.querySelector('[data-frame="f300.jpg"]')).toBeNull();
    const img = document.querySelector<HTMLImageElement>('.film-cell img');
    expect(img?.getAttribute('src')).toContain('max_size=160');
    unmount();
  });

  it('updates the rendered window after scrolling', () => {
    const frames = makeFrames(300);
    const { unmount } = render(
      <Filmstrip
        subject="0001"
        series="high"
        frames={frames}
        currentFrame={null}
        context={null}
        onSelectFrame={vi.fn()}
      />,
    );
    const scroll = document.querySelector<HTMLElement>('.film-scroll');
    expect(scroll).not.toBeNull();
    Object.defineProperty(scroll!, 'clientWidth', {
      configurable: true,
      value: 330,
    });
    scroll!.scrollLeft = STEP * 120;
    act(() => {
      scroll!.dispatchEvent(new Event('scroll'));
    });
    const cells = document.querySelectorAll('.film-cell-wrap');
    expect(cells.length).toBeGreaterThan(0);
    expect(cells.length).toBeLessThan(60);
    expect(document.querySelector('[data-frame="f1.jpg"]')).toBeNull();
    expect(document.querySelector('[data-frame="f116.jpg"]')).not.toBeNull();
    expect(document.querySelector('[data-frame="f300.jpg"]')).toBeNull();
    unmount();
  });

  it('scrolls the current frame into view and changes visible cells', async () => {
    const frames = makeFrames(300);
    let setFrame!: (name: string) => void;
    function Harness() {
      const [currentFrame, updateFrame] = useState<string | null>('f1.jpg');
      setFrame = updateFrame;
      return (
        <Filmstrip
          subject="0001"
          series="high"
          frames={frames}
          currentFrame={currentFrame}
          context={null}
          onSelectFrame={updateFrame}
        />
      );
    }
    const { unmount } = render(<Harness />);
    expect(
      document.querySelector('.film-cell-wrap[data-frame="f1.jpg"] .film-cell.is-active'),
    ).not.toBeNull();

    act(() => {
      setFrame('f200.jpg');
    });
    await flush();
    expect(document.querySelector('[data-frame="f1.jpg"]')).toBeNull();
    expect(document.querySelector('[data-frame="f200.jpg"]')).not.toBeNull();
    expect(
      document.querySelector('.film-cell-wrap[data-frame="f200.jpg"] .film-cell.is-active'),
    ).not.toBeNull();
    unmount();
  });

  it('keeps the active thumbnail eager/high priority and prefetches only adjacent frames', async () => {
    class FakeImage {
      static sources: string[] = [];
      decoding = '';
      private source = '';

      get src() {
        return this.source;
      }

      set src(value: string) {
        this.source = value;
        FakeImage.sources.push(value);
      }
    }
    vi.stubGlobal('Image', FakeImage);
    const frames = makeFrames(20);
    const { unmount } = render(
      <Filmstrip
        subject="0001"
        series="high"
        frames={frames}
        currentFrame="f3.jpg"
        context={null}
        onSelectFrame={vi.fn()}
      />,
    );
    await flush();
    const active = document.querySelector<HTMLImageElement>(
      '.film-cell-wrap[data-frame="f3.jpg"] img',
    );
    expect(active?.getAttribute('loading')).toBe('eager');
    expect(active?.getAttribute('fetchpriority')).toBe('high');
    expect(computeFilmstripPrefetchIndices({ currentIndex: 2, frameCount: 6, radius: 2 })).toEqual([
      3, 1, 4, 0,
    ]);
    expect(FakeImage.sources).toHaveLength(4);
    expect(FakeImage.sources.every((src) => !src.includes('frame=f3.jpg'))).toBe(true);
    expect(FakeImage.sources.every((src) => src.includes('max_size=160'))).toBe(true);
    unmount();
  });

  it('shows the skeleton placeholder until load and keeps the failure state', async () => {
    class FakeImage {
      decoding = '';
      src = '';
    }
    vi.stubGlobal('Image', FakeImage);
    const frames = makeFrames(2);
    const { unmount } = render(
      <Filmstrip
        subject="0001"
        series="high"
        frames={frames}
        currentFrame="f1.jpg"
        context={null}
        onSelectFrame={vi.fn()}
      />,
    );
    await flush();
    const first = document.querySelector<HTMLElement>(
      '.film-cell-wrap[data-frame="f1.jpg"]',
    );
    const firstImg = first?.querySelector<HTMLImageElement>('img');
    expect(first?.querySelector('.film-placeholder')).not.toBeNull();
    expect(firstImg?.className).not.toContain('is-loaded');
    act(() => {
      firstImg?.dispatchEvent(new Event('load'));
    });
    expect(firstImg?.className).toContain('is-loaded');
    expect(first?.querySelector('.film-placeholder')).toBeNull();

    const second = document.querySelector<HTMLElement>(
      '.film-cell-wrap[data-frame="f2.jpg"]',
    );
    const secondImg = second?.querySelector<HTMLImageElement>('img');
    act(() => {
      secondImg?.dispatchEvent(new Event('error'));
    });
    expect(second?.querySelector('.film-failed')).not.toBeNull();
    expect(second?.querySelector('.film-placeholder')).toBeNull();
    unmount();
  });

  it('does not render the scroll content when collapsed', () => {
    const frames = makeFrames(20);
    const { unmount } = render(
      <Filmstrip
        subject="0001"
        series="high"
        frames={frames}
        currentFrame="f1.jpg"
        context={null}
        collapsed
        onToggleCollapsed={vi.fn()}
        onSelectFrame={vi.fn()}
      />,
    );
    expect(document.querySelector('.film-scroll')).toBeNull();
    expect(document.querySelectorAll('.film-cell-wrap')).toHaveLength(0);
    expect(document.body.textContent).toContain('已确认');
    unmount();
  });
});
