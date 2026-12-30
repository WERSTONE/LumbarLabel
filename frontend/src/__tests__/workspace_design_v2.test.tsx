import { afterEach, describe, expect, it, vi } from 'vitest';
import { Sidebar } from '../components/Sidebar';
import { Toolbar } from '../components/Toolbar';
import type { FrameInfo, SeriesInfo, SubjectSummary } from '../api/types';
import type { TemplateDraft } from '../state';
import { click, render } from './test_utils';

const subjects: SubjectSummary[] = [
  {
    name: '0001',
    path: 'D:/data/0001',
    series: [
      { name: 'high', kind: 'high_dose', count: 3 },
      { name: 'low', kind: 'low_dose', count: 2 },
    ],
    total_images: 5,
  },
];

const seriesList: SeriesInfo[] = [
  { name: 'high', kind: 'high_dose', count: 3 },
  { name: 'low', kind: 'low_dose', count: 2 },
];

const frames: FrameInfo[] = [
  { name: 'f1.jpg', stem: 'f1', status: 'confirmed', ai_drafts: 0 },
  { name: 'f2.jpg', stem: 'f2', status: 'draft', ai_drafts: 1 },
  { name: 'f3.jpg', stem: 'f3', status: 'none', ai_drafts: 0 },
];

const emptySidebarProps = {
  subjects: [] as SubjectSummary[],
  subject: null,
  onSelectSubject: vi.fn(),
  seriesList: [] as SeriesInfo[],
  series: null,
  onSelectSeries: vi.fn(),
  frames: [] as FrameInfo[],
  currentFrame: null,
  onSelectFrame: vi.fn(),
  loadingSubjects: false,
  loadingFrames: false,
  framesError: null,
  onRetryFrames: vi.fn(),
};

function sidebarProps() {
  return {
    subjects,
    subject: '0001',
    onSelectSubject: vi.fn(),
    seriesList,
    series: 'high',
    onSelectSeries: vi.fn(),
    frames,
    currentFrame: 'f2.jpg',
    onSelectFrame: vi.fn(),
    loadingSubjects: false,
    loadingFrames: false,
    framesError: null,
    onRetryFrames: vi.fn(),
  };
}

function toolbarProps() {
  return {
    hasFrame: true,
    vertebra: 'L3' as const,
    onSelectVertebra: vi.fn(),
    templateSet: new Set<string>(['L3']),
    recordedSet: new Set<string>(['L2']),
    candidateActive: false,
    candidateVertebra: null,
    templateDraft: null,
    hasTemplate: true,
    canSaveTemplate: false,
    canToggleArcLong: false,
    canSaveDraft: true,
    canConfirm: true,
    canDelete: false,
    canMissing: true,
    canFlip: true,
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

const draft: TemplateDraft = {
  vertebra: 'L3',
  sourceImage: 'D:/data/0001/high/f1.jpg',
  contour: [],
  closed: true,
  arcStart: 0,
  arcEnd: 2,
  arcLong: false,
  sign: 1,
  stage: 'ready',
  editingSource: null,
};

afterEach(() => {
  document.body.innerHTML = '';
  vi.restoreAllMocks();
});

describe('Sidebar v2 structure', () => {
  it('uses a restrained colour dot per series row and keeps kind/count metadata accessible', () => {
    const props = sidebarProps();
    const { unmount } = render(<Sidebar {...props} />);

    expect(document.querySelector('.series-kind')).toBeNull();
    const rows = Array.from(
      document.querySelectorAll<HTMLButtonElement>('.series-row'),
    );
    expect(rows).toHaveLength(2);

    const highRow = rows[0];
    expect(highRow.querySelector('.series-dot.kind-high_dose')).not.toBeNull();
    expect(highRow.querySelector('.series-name')?.textContent).toBe('high');
    expect(highRow.querySelector('.series-count')?.textContent).toBe('3');
    expect(highRow.getAttribute('title')).toBe('high · 高剂量 · 3 帧');
    expect(highRow.getAttribute('aria-label')).toBe('high · 高剂量 · 3 帧');
    expect(highRow.getAttribute('aria-pressed')).toBe('true');
    expect(highRow.classList.contains('is-active')).toBe(true);

    const lowRow = rows[1];
    expect(lowRow.querySelector('.series-dot.kind-low_dose')).not.toBeNull();
    expect(lowRow.getAttribute('aria-pressed')).toBe('false');
    expect(lowRow.getAttribute('title')).toContain('低剂量');
    click(lowRow);
    expect(props.onSelectSeries).toHaveBeenCalledWith('low');
    unmount();
  });

  it('keeps search full-width and filters in a separate segmented row that filters frames', () => {
    const props = sidebarProps();
    const { unmount } = render(<Sidebar {...props} />);

    const searchRow = document.querySelector('.search-row');
    expect(searchRow).not.toBeNull();
    const searchField = searchRow?.querySelector('.search-field');
    expect(searchField?.querySelector('input[aria-label="搜索帧号或文件名"]')).not.toBeNull();
    const segmented = searchRow?.querySelector('.filter-segmented');
    expect(segmented).not.toBeNull();
    expect(searchField?.parentElement).toBe(searchRow);
    expect(segmented?.parentElement).toBe(searchRow);

    const filters = Array.from(
      segmented?.querySelectorAll<HTMLButtonElement>('.filter-toggle') ?? [],
    );
    expect(filters).toHaveLength(2);
    expect(filters[0].textContent?.trim()).toBe('未完成');
    expect(filters[1].textContent?.trim()).toBe('AI');
    expect(filters[0].getAttribute('title')).toContain('未完成');
    expect(filters[1].getAttribute('aria-label')).toContain('AI 草稿');

    // Virtualized frame rows keep the active-state landmark and AI marker.
    const active = document.querySelector<HTMLButtonElement>('.frame-row.is-active');
    expect(active?.getAttribute('aria-current')).toBe('true');
    expect(active?.textContent).toContain('f2');
    expect(active?.querySelector('.status-dot')).not.toBeNull();
    expect(active?.querySelector('.sidebar-ai-tag')?.textContent).toBe('AI');
    expect(
      (document.querySelector('.frame-list-virtual') as HTMLElement | null)?.style.height,
    ).toBe(`${frames.length * 30}px`);

    click(filters[0]);
    expect(filters[0].getAttribute('aria-pressed')).toBe('true');
    expect(filters[0].classList.contains('is-active')).toBe(true);
    expect(document.querySelectorAll('.frame-row')).toHaveLength(2);

    click(filters[1]);
    expect(filters[1].getAttribute('aria-pressed')).toBe('true');
    expect(document.querySelectorAll('.frame-row')).toHaveLength(1);
    expect(document.querySelector('.frame-row')?.textContent).toContain('f2');
    unmount();
  });

  it('keeps compact empty state copy intact', () => {
    const { unmount } = render(<Sidebar {...emptySidebarProps} />);
    expect(document.body.textContent).toContain('暂无对象');
    expect(document.body.textContent).toContain('暂无序列');
    expect(document.body.textContent).toContain('暂无帧');
    unmount();
  });
});

describe('Toolbar v2 structure', () => {
  it('keeps one primary action, one accent-soft place action, and a 30px control grammar', () => {
    const props = toolbarProps();
    const { unmount } = render(<Toolbar {...props} />);

    expect(document.querySelectorAll('.tool-divider')).toHaveLength(3);
    const segButtons = Array.from(
      document.querySelectorAll<HTMLButtonElement>('.vertebra-group .seg-btn'),
    );
    expect(segButtons).toHaveLength(6);
    const activeSeg = document.querySelector<HTMLButtonElement>('.seg-btn.is-active');
    expect(activeSeg?.textContent).toContain('L3');
    expect(activeSeg?.getAttribute('aria-pressed')).toBe('true');

    const place = document.querySelector('.toolbar-place-btn');
    expect(place?.querySelector('.btn-label')?.textContent).toBe('放置模板');
    expect(place?.classList.contains('btn-accent-soft')).toBe(false);

    const fit = document.querySelector('.toolbar-fit-btn');
    expect(fit?.getAttribute('aria-label')).toBe('适合窗口');
    expect(fit?.querySelector('.btn-label')?.textContent).toBe('适合');

    const primaries = document.querySelectorAll('.toolbar .btn-primary');
    expect(primaries).toHaveLength(1);
    expect(primaries[0].textContent).toContain('确认');

    const saveDraft = document.querySelector('.actions-group .btn:not(.icon-btn):not(.btn-primary)');
    expect(saveDraft?.textContent).toContain('保存草稿');
    expect(saveDraft?.classList.contains('btn-primary')).toBe(false);

    const overlayButton = document.querySelector<HTMLButtonElement>(
      'button[aria-label="显示已有标注"]',
    );
    expect(overlayButton?.getAttribute('aria-pressed')).toBe('true');
    expect(overlayButton?.classList.contains('is-active')).toBe(true);

    const dropdowns = document.querySelectorAll('.toolbar .toolbar-dropdown .dropdown-trigger');
    expect(dropdowns).toHaveLength(2);

    for (const button of Array.from(
      document.querySelectorAll<HTMLButtonElement>('.toolbar button'),
    )) {
      const name = button.getAttribute('aria-label') || button.textContent?.trim();
      expect(name).toBeTruthy();
      expect(button.getAttribute('title')).toBeTruthy();
    }
    unmount();
  });

  it('keeps template-draft mode neutral with a single primary save action', () => {
    const props = {
      ...toolbarProps(),
      templateDraft: draft,
      canToggleArcLong: true,
      canSaveTemplate: true,
    };
    const { unmount } = render(<Toolbar {...props} />);

    expect(document.querySelectorAll('.tool-divider')).toHaveLength(3);
    const chip = document.querySelector('.tool-mode-chip');
    expect(chip?.textContent).toContain('模板编辑');
    expect(document.querySelectorAll('.toolbar .btn-accent-soft')).toHaveLength(0);

    const primaries = document.querySelectorAll('.toolbar .btn-primary');
    expect(primaries).toHaveLength(1);
    expect(primaries[0].textContent).toContain('保存模板');

    const arcButton = Array.from(
      document.querySelectorAll<HTMLButtonElement>('.toolbar button'),
    ).find((button) => button.textContent?.includes('短弧'));
    expect(arcButton?.getAttribute('title')).toContain('当前：短弧');
    unmount();
  });
});
