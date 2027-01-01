export interface OverlayAnchorBox {
  minX: number;
  minY: number;
  maxX: number;
  maxY: number;
}

export interface SelectionOverlayPlacement {
  left: number;
  top: number;
  placement: 'top' | 'right' | 'left' | 'bottom';
}

function overlapArea(a: OverlayAnchorBox, b: OverlayAnchorBox): number {
  const x1 = Math.max(a.minX, b.minX);
  const y1 = Math.max(a.minY, b.minY);
  const x2 = Math.min(a.maxX, b.maxX);
  const y2 = Math.min(a.maxY, b.maxY);
  if (x2 <= x1 || y2 <= y1) return 0;
  return (x2 - x1) * (y2 - y1);
}

/**
 * Place the floating composer near the selected annotation while avoiding the
 * contour box and keeping the capsule inside the canvas viewport.
 */
export function placeSelectionOverlay(options: {
  anchorBox: OverlayAnchorBox;
  canvasWidth: number;
  canvasHeight: number;
  overlayWidth: number;
  overlayHeight: number;
  margin?: number;
  gap?: number;
}): SelectionOverlayPlacement {
  const {
    anchorBox,
    canvasWidth,
    canvasHeight,
    overlayWidth,
    overlayHeight,
    margin = 8,
    gap = 10,
  } = options;
  const width = Math.max(1, overlayWidth);
  const height = Math.max(1, overlayHeight);
  const safeCanvasWidth = Math.max(0, canvasWidth);
  const safeCanvasHeight = Math.max(0, canvasHeight);
  const maxLeft = Math.max(margin, safeCanvasWidth - width - margin);
  const maxTop = Math.max(margin, safeCanvasHeight - height - margin);
  const anchorCx = (anchorBox.minX + anchorBox.maxX) / 2;
  const anchorCy = (anchorBox.minY + anchorBox.maxY) / 2;

  const rawCandidates: Array<{
    left: number;
    top: number;
    placement: SelectionOverlayPlacement['placement'];
  }> = [
    {
      left: anchorBox.maxX + gap,
      top: anchorCy - height / 2,
      placement: 'right',
    },
    {
      left: anchorCx - width / 2,
      top: anchorBox.minY - height - gap - 24,
      placement: 'top',
    },
    {
      left: anchorBox.minX - width - gap,
      top: anchorCy - height / 2,
      placement: 'left',
    },
    {
      left: anchorCx - width / 2,
      top: anchorBox.maxY + gap,
      placement: 'bottom',
    },
  ];

  let best: SelectionOverlayPlacement | null = null;
  let bestScore = Number.POSITIVE_INFINITY;
  rawCandidates.forEach((candidate, index) => {
    const left = Math.min(Math.max(margin, candidate.left), maxLeft);
    const top = Math.min(Math.max(margin, candidate.top), maxTop);
    const box: OverlayAnchorBox = {
      minX: left,
      minY: top,
      maxX: left + width,
      maxY: top + height,
    };
    const overlap = overlapArea(box, anchorBox) * 4;
    const overflow =
      Math.abs(left - candidate.left) + Math.abs(top - candidate.top);
    const score = overlap * 1000 + overflow + index * 0.01;
    if (score < bestScore) {
      bestScore = score;
      best = { left, top, placement: candidate.placement };
    }
  });

  return best ?? {
    left: Math.min(Math.max(margin, anchorBox.maxX + gap), maxLeft),
    top: Math.min(Math.max(margin, anchorCy - height / 2), maxTop),
    placement: 'right',
  };
}
