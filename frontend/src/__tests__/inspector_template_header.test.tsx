import { describe, expect, it, vi } from 'vitest';
import { Inspector } from '../components/Inspector';
import type { TemplateVariant, Vertebra } from '../api/types';
import type { TemplateDraft } from '../state';
import { click, findButton, pressKey, render } from './test_utils';

const activeTemplate: TemplateVariant = {
  vertebra: 'S1',
  version: 2,
  source_image: 'series/frame-01.png',
  active: true,
  angle_deg: 4.5,
  sign: 1,
  area_px2: 1200,
  linear_size_px: 36,
  centroid: [40, 30],
  contour: [
    [10, 10],
    [50, 10],
    [50, 40],
    [10, 40],
  ],
};

const draft: TemplateDraft = {
  vertebra: 'S1',
  sourceImage: 'series/frame-01.png',
  contour: [],
  closed: true,
  arcStart: null,
  arcEnd: null,
  arcLong: false,
  sign: 1,
  stage: 'endplate',
  editingSource: null,
};

type InspectorProps = Parameters<typeof Inspector>[0];

function inspectorProps(overrides: Partial<InspectorProps> = {}): InspectorProps {
  return {
    context: null,
    vertebra: 'S1' as Vertebra,
    selected: null,
    candidate: null,
    activeTemplate: null,
    variants: [],
    templateChoice: null,
    frameStats: {
      recorded: 0,
      measured: 0,
      missing: 0,
      drafts: 0,
      unrecorded: ['L1', 'L2', 'L3', 'L4', 'L5', 'S1'] as Vertebra[],
    },
    canPlaceTemplate: false,
    canSaveDraft: false,
    canConfirm: false,
    canConfirmFrame: false,
    canDelete: false,
    canMissing: false,
    canEdit: false,
    canFlip: false,
    busy: null,
    guidance: null,
    onApplyGuidance: vi.fn(),
    onDismissGuidance: vi.fn(),
    onSelectMeasurement: vi.fn(),
    onSelectVariant: vi.fn(),
    onPlaceTemplate: vi.fn(),
    onEditSelected: vi.fn(),
    onFlip: vi.fn(),
    onSaveDraft: vi.fn(),
    onConfirm: vi.fn(),
    onConfirmFrame: vi.fn(),
    onDelete: vi.fn(),
    onMissing: vi.fn(),
    templateDraft: null,
    templateDraftGeometry: null,
    onNewTemplate: vi.fn(),
    onEditTemplate: vi.fn(),
    onDeleteTemplate: vi.fn(),
    onImportTemplate: vi.fn(),
    onOpenTemplateLibrary: vi.fn(),
    onToggleDraftArc: vi.fn(),
    onRewindDraft: vi.fn(),
    onSaveTemplate: vi.fn(),
    onCancelDraft: vi.fn(),
    canSaveTemplate: false,
    canBatch: false,
    canCarry: false,
    onBatchApply: vi.fn(),
    onCarryPrevious: vi.fn(),
    repeatId: null,
    ...overrides,
  };
}

function menuItems(): HTMLButtonElement[] {
  return Array.from(document.querySelectorAll<HTMLButtonElement>('[role="menuitem"]'));
}

describe('Inspector template header layout', () => {
  it('places the title, chip and direct actions on the left and 放置 on the right in one row', () => {
    const props = inspectorProps();
    const { unmount } = render(<Inspector {...props} />);

    const head = document.querySelector<HTMLElement>('.template-card .card-head');
    expect(head).not.toBeNull();
    const children = Array.from(head?.children ?? []);
    expect(children).toHaveLength(2);
    expect(children[0].classList.contains('template-head-left')).toBe(true);
    expect(children[1].classList.contains('template-place-btn')).toBe(true);

    const left = children[0];
    expect(left.querySelector('.card-title')?.textContent).toBe('当前模板');
    expect(left.querySelector('.chip')?.textContent).toBe('S1');

    const importButton = left.querySelector<HTMLButtonElement>('.template-import-btn');
    const libraryButton = left.querySelector<HTMLButtonElement>('.template-library-btn');
    const moreButton = left.querySelector<HTMLButtonElement>(
      'button[aria-label="模板操作"]',
    );
    expect(importButton?.textContent?.trim()).toBe('导入');
    expect(libraryButton?.textContent?.trim()).toBe('模板库');
    expect(importButton?.disabled).toBe(false);
    expect(libraryButton?.disabled).toBe(false);
    expect(moreButton).not.toBeNull();
    expect(moreButton?.getAttribute('title')).toBe('模板操作');
    expect(moreButton?.getAttribute('aria-haspopup')).toBe('menu');
    expect(left.querySelectorAll('.btn-icon-plain')).toHaveLength(0);

    const place = children[1] as HTMLButtonElement;
    expect(place.textContent?.replace(/\s+/g, ' ').trim()).toBe('放置');
    expect(place.disabled).toBe(true);
    expect(place.getAttribute('title')).toBe('当前椎体还没有模板');
    expect(head?.contains(left)).toBe(true);
    unmount();
  });

  it('opens 模板操作 with keyboard and exposes new/edit/delete with correct disabled states', () => {
    const props = inspectorProps();
    const { unmount } = render(<Inspector {...props} />);

    const trigger = document.querySelector<HTMLButtonElement>(
      'button[aria-label="模板操作"]',
    );
    expect(trigger).not.toBeNull();
    trigger?.focus();
    pressKey('ArrowDown', trigger!);

    const items = menuItems();
    expect(items.map((item) => item.textContent?.trim())).toEqual([
      '新建模板',
      '编辑当前模板',
      '删除当前模板',
    ]);
    expect(items.map((item) => item.disabled)).toEqual([false, true, true]);
    expect(items[1]?.getAttribute('title')).toContain('编辑当前模板轮廓');
    expect(items[2]?.getAttribute('title')).toBe('删除当前模板');
    expect(items[2]?.classList.contains('is-danger')).toBe(true);

    pressKey('Escape', items[0] ?? document.body);
    expect(document.querySelector('[role="menu"]')).toBeNull();

    click(trigger);
    const newItem = menuItems()[0];
    click(newItem);
    expect(props.onNewTemplate).toHaveBeenCalledTimes(1);
    expect(document.querySelector('[role="menu"]')).toBeNull();
    unmount();
  });

  it('enables edit/delete actions for the active template and runs their menu callbacks', () => {
    const props = inspectorProps({
      activeTemplate,
      variants: [activeTemplate],
      canPlaceTemplate: true,
    });
    const { unmount } = render(<Inspector {...props} />);

    const trigger = document.querySelector<HTMLButtonElement>(
      'button[aria-label="模板操作"]',
    );
    click(trigger);
    let items = menuItems();
    expect(items.map((item) => item.disabled)).toEqual([false, false, false]);

    click(items[1]);
    expect(props.onEditTemplate).toHaveBeenCalledTimes(1);
    expect(document.querySelector('[role="menu"]')).toBeNull();

    click(trigger);
    items = menuItems();
    click(items[2]);
    expect(props.onDeleteTemplate).toHaveBeenCalledTimes(1);
    unmount();
  });

  it('keeps all template actions locked with reasons in blind mode', () => {
    const props = inspectorProps({
      activeTemplate,
      variants: [activeTemplate],
      canPlaceTemplate: true,
      repeatId: 'R1',
    });
    const { unmount } = render(<Inspector {...props} />);

    expect(findButton('导入')?.disabled).toBe(true);
    expect(findButton('模板库')?.disabled).toBe(true);
    expect(findButton('导入')?.getAttribute('title')).toContain(
      '盲标模式下不可修改共享模板',
    );
    expect(findButton('模板库')?.getAttribute('title')).toContain(
      '盲标模式下不可修改共享模板',
    );

    const trigger = document.querySelector<HTMLButtonElement>(
      'button[aria-label="模板操作"]',
    );
    click(trigger);
    const items = menuItems();
    expect(items.map((item) => item.disabled)).toEqual([true, true, true]);
    for (const item of items) {
      expect(item.getAttribute('title')).toContain('盲标模式下不可修改共享模板');
    }
    unmount();
  });

  it('shows only the draft title, vertebra chip and stage chip in template edit mode', () => {
    const props = inspectorProps({ templateDraft: draft });
    const { unmount } = render(<Inspector {...props} />);

    const head = document.querySelector<HTMLElement>('.template-card .card-head');
    expect(head?.querySelector('.card-title')?.textContent).toBe('模板编辑');
    expect(head?.querySelector('.template-head-left')).toBeNull();
    const chips = Array.from(head?.querySelectorAll('.chip') ?? []).map((chip) =>
      chip.textContent?.trim(),
    );
    expect(chips).toEqual(['S1', '选终板']);
    expect(head?.querySelector('.template-place-btn')).toBeNull();
    expect(head?.querySelector('button[aria-label="模板操作"]')).toBeNull();
    expect(head?.querySelector('.template-import-btn')).toBeNull();
    expect(head?.querySelector('.template-library-btn')).toBeNull();
    expect(head?.querySelector('.card-head-right .chip:last-child')?.textContent?.trim()).toBe(
      '选终板',
    );
    unmount();
  });
});
