export const FILM_CELL_WIDTH = 66;
export const FILM_CELL_GAP = 8;
export const FILM_STEP = FILM_CELL_WIDTH + FILM_CELL_GAP;
export const FILM_OVERSCAN = 5;
export const FILM_CELLS_HEIGHT = 86;
export const FILM_FALLBACK_VIEWPORT_WIDTH = 1000;
export const FILM_SCROLL_EDGE_MARGIN = 8;
export const FILM_THUMBNAIL_MAX_SIZE = 160;

export interface FilmstripWindow {
  firstIndex: number;
  lastIndex: number;
}

export interface FilmstripScrollTarget {
  shouldScroll: boolean;
  target: number;
}

export function computeFilmstripWindow(params: {
  frameCount: number;
  scrollLeft: number;
  viewportWidth: number;
  overscan?: number;
}): FilmstripWindow {
  const frameCount = Math.max(0, Math.floor(params.frameCount));
  if (frameCount === 0) return { firstIndex: 0, lastIndex: -1 };
  const viewport =
    params.viewportWidth > 0
      ? params.viewportWidth
      : FILM_FALLBACK_VIEWPORT_WIDTH;
  const trackWidth = frameCount * FILM_STEP - FILM_CELL_GAP;
  const maxScroll = Math.max(0, trackWidth - viewport);
  const viewStart = Math.min(Math.max(params.scrollLeft, 0), maxScroll);
  const viewEnd = viewStart + viewport;
  const overscan = params.overscan ?? FILM_OVERSCAN;
  const firstIndex = Math.max(0, Math.floor(viewStart / FILM_STEP) - overscan);
  const lastIndex = Math.min(
    frameCount - 1,
    Math.floor(viewEnd / FILM_STEP) + overscan,
  );
  return { firstIndex, lastIndex };
}

export function isFarFilmstripJump(
  distance: number,
  viewportWidth: number,
): boolean {
  const viewport =
    viewportWidth > 0 ? viewportWidth : FILM_FALLBACK_VIEWPORT_WIDTH;
  return (
    Math.abs(distance) > viewport * 2 ||
    Math.abs(distance) > FILM_STEP * 12
  );
}

export function computeFilmstripScrollTarget(params: {
  index: number;
  frameCount: number;
  scrollLeft: number;
  viewportWidth: number;
}): FilmstripScrollTarget {
  const viewport =
    params.viewportWidth > 0
      ? params.viewportWidth
      : FILM_FALLBACK_VIEWPORT_WIDTH;
  const trackWidth = Math.max(
    0,
    params.frameCount * FILM_STEP - FILM_CELL_GAP,
  );
  const maxScroll = Math.max(0, trackWidth - viewport);
  const currentScroll = Math.min(Math.max(params.scrollLeft, 0), maxScroll);
  const left = params.index * FILM_STEP;
  const shouldScroll =
    left < currentScroll + FILM_SCROLL_EDGE_MARGIN ||
    left + FILM_CELL_WIDTH > currentScroll + viewport - FILM_SCROLL_EDGE_MARGIN;
  if (!shouldScroll) return { shouldScroll: false, target: currentScroll };
  const target = Math.min(
    Math.max(left - (viewport - FILM_CELL_WIDTH) / 2, 0),
    maxScroll,
  );
  return { shouldScroll: true, target };
}

export function computeFilmstripPrefetchIndices(params: {
  currentIndex: number;
  frameCount: number;
  radius?: number;
}): number[] {
  const frameCount = Math.max(0, Math.floor(params.frameCount));
  const current = Math.floor(params.currentIndex);
  if (
    frameCount === 0 ||
    !Number.isFinite(current) ||
    current < 0 ||
    current >= frameCount
  ) {
    return [];
  }
  const radius = Math.max(0, Math.floor(params.radius ?? 2));
  const indices: number[] = [];
  for (let offset = 1; offset <= radius; offset += 1) {
    const ahead = current + offset;
    if (ahead < frameCount) indices.push(ahead);
    const behind = current - offset;
    if (behind >= 0) indices.push(behind);
  }
  return indices;
}
