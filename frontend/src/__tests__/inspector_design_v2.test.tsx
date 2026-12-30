import type { ComponentProps } from 'react';
import { afterEach, describe, expect, it, vi } from 'vitest';
import { Inspector } from '../components/Inspector';
import type {
  ContextResponse,
  GuidanceSuggestion,
  Measurement,
  MissingRecord,
  TemplateVariant,
} from '../api/types';
import type { Candidate, TemplateDraft } from '../state';
import { click, findButton, render } from './test_utils';

const template: TemplateVariant = {
  vertebra: 'L3',
  version: 1,
  source_image: 'D:/data/0001/high/f1.jpg',
  active: true,
  angle_deg: -5.5,
  sign: 1,
  area_px2: 1200,
  linear_size_px: 34.6,
  centroid: [100, 100],
  contour: [
    [80, 90],
    [120, 90],
    [120, 110],
    [80, 110],
  ],
  endplate: {
    angle_deg: -5.5,
    sign: 1,
    arc_points: [
      [90, 90],
      [110, 90],
    ],
  },
};

const measurement: Measurement = {
  vertebra: 'L3',
  source: 'template',
  template_version: 1,
  template_source: template.source_image,
  contour: template.contour,
  centroid: [100, 100],
  angle_deg: -4.5,
  sign: 1,
  area_px2: 1323,
  review_state: 'draft',
  direction_status: 'measured',
  edge_score: 0.87,
  transform: { cx: 100, cy: 100, lam: 1.05, phi_deg: 2 },
};

const missing: MissingRecord = {
  vertebra: 'L4',
  reason: 'out_of_view',
  note: '下缘超出视野',
  review_state: 'confirmed',
  source: 'human',
};

const context: ContextResponse = {
  subject: '0001',
  series: 'high',
  frame: 'f1.jpg',
  frame_index: 0,
  frame_count: 1,
  frame_status: 'draft',
  templates: { L3: [template] },
  frame_detail: {
    frame_status: 'draft',
    vertebrae: { L3: measurement },
    missing: { L4: missing },
  },
};

const candidate: Candidate = {
  vertebra: 'L3',
  template,
  transform: { cx: 100, cy: 100, lam: 1.02, phi_deg: 1 },
  sign: 1,
  stage: 'place',
  editing: false,
};

const guidance: GuidanceSuggestion & { key: string } = {
  key: 'suggestion-1',
  dx: 2,
  dy: -1,
  baseline_score: 0.5,
  best_score: 0.82,
  gain: 0.32,
};

const draft: TemplateDraft = {
  vertebra: 'L3',
  sourceImage: 'D:/data/0001/high/f1.jpg',
  contour: [
    [80, 90],
    [120, 90],
    [120, 110],
    [80, 110],
  ],
  closed: true,
  arcStart: 0,
  arcEnd: 1,
  arcLong: false,
  sign: 1,
  stage: 'contour',
  editingSource: null,
};

function inspectorProps(
  overrides: Partial<ComponentProps<typeof Inspector>> = {},
): ComponentProps<typeof Inspector> {
  const base: ComponentProps<typeof Inspector> = {
    context: null,
    vertebra: 'L3',
    selected: null,
    candidate: null,
    activeTemplate: null,
    variants: [],
    templateChoice: null,
    templateChoices: {},
    frameStats: {
      recorded: 0,
      measured: 0,
      missing: 0,
      drafts: 0,
      unrecorded: ['L1', 'L2', 'L3', 'L4', 'L5', 'S1'],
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
  };
  return { ...base, ...overrides };
}

function openTemplateMenu(): HTMLButtonElement[] {
  const trigger = document.querySelector<HTMLButtonElement>(
    'button[aria-label="模板操作"]',
  );
  expect(trigger).not.toBeNull();
  expect(trigger?.getAttribute('title')).toBe('模板操作');
  click(trigger);
  return Array.from(document.querySelectorAll<HTMLButtonElement>('[role="menuitem"]'));
}

afterEach(() => {
  document.body.innerHTML = '';
  vi.restoreAllMocks();
});

describe('Inspector V2 template section', () => {
  it('keeps card order and moves low-frequency template actions into the overflow menu', () => {
    const props = inspectorProps();
    const { unmount } = render(<Inspector {...props} />);

    const cards = Array.from(
      document.querySelectorAll<HTMLElement>('.inspector-scroll > section'),
    );
    expect(cards.map((card) => card.className)).toEqual([
      'card template-card',
      'card readout-card',
      'card measurements-card',
    ]);

    const header = document.querySelector('.template-card .card-head');
    expect(header?.querySelector('.card-title')?.textContent).toBe('当前模板');
    expect(header?.querySelector('.chip-muted')?.textContent).toBe('L3');
    expect(header?.contains(document.querySelector('button[aria-label="模板操作"]'))).toBe(
      true,
    );

    const menuItems = openTemplateMenu();
    expect(menuItems.map((item) => item.querySelector('.action-menu-item-label')?.textContent)).toEqual([
      '新建模板',
      '编辑当前模板',
      '删除当前模板',
    ]);
    expect(menuItems[0].disabled).toBe(false);
    expect(menuItems[1].disabled).toBe(true);
    expect(menuItems[2].disabled).toBe(true);
    expect(menuItems[2].className).toContain('is-danger');

    click(menuItems[0]);
    expect(props.onNewTemplate).toHaveBeenCalledTimes(1);
    expect(document.querySelector('[role="menu"]')).toBeNull();
    unmount();
  });

  it('wires template menu edit/delete and preserves disabled semantics in blind mode', () => {
    const activeProps = inspectorProps({ activeTemplate: template, variants: [template] });
    const { unmount } = render(<Inspector {...activeProps} />);
    let menuItems = openTemplateMenu();
    expect(menuItems.every((item) => !item.disabled)).toBe(true);
    click(menuItems[1]);
    expect(activeProps.onEditTemplate).toHaveBeenCalledTimes(1);

    menuItems = openTemplateMenu();
    click(menuItems[2]);
    expect(activeProps.onDeleteTemplate).toHaveBeenCalledTimes(1);
    unmount();

    const blindProps = inspectorProps({
      activeTemplate: template,
      variants: [template],
      repeatId: 'R1',
    });
    const second = render(<Inspector {...blindProps} />);
    menuItems = openTemplateMenu();
    for (const item of menuItems) {
      expect(item.disabled).toBe(true);
      expect(item.getAttribute('title')).toContain('盲标模式下不可修改共享模板');
    }
    click(menuItems[0]);
    click(menuItems[1]);
    click(menuItems[2]);
    expect(blindProps.onNewTemplate).not.toHaveBeenCalled();
    expect(blindProps.onEditTemplate).not.toHaveBeenCalled();
    expect(blindProps.onDeleteTemplate).not.toHaveBeenCalled();
    second.unmount();
  });

  it('renders the 30px action row with 导入/模板库/放置 callbacks and disabled titles', () => {
    const props = inspectorProps({
      activeTemplate: template,
      variants: [template],
      canPlaceTemplate: true,
    });
    const { unmount } = render(<Inspector {...props} />);

    const row = document.querySelector('.template-action-row');
    expect(row).not.toBeNull();
    expect(row?.querySelectorAll('button')).toHaveLength(3);
    const place = findButton('放置');
    const importButton = findButton('导入');
    const libraryButton = findButton('模板库');
    expect(place).not.toBeNull();
    expect(place?.className).toContain('template-place-btn');
    expect(place?.title).toBe('在当前椎体放置模板（T）');
    expect(importButton?.title).toContain('从其他对象导入模板');
    expect(libraryButton?.title).toContain('打开共享模板库');

    click(place);
    click(importButton);
    click(libraryButton);
    expect(props.onPlaceTemplate).toHaveBeenCalledTimes(1);
    expect(props.onImportTemplate).toHaveBeenCalledTimes(1);
    expect(props.onOpenTemplateLibrary).toHaveBeenCalledTimes(1);
    unmount();

    const blocked = inspectorProps({ repeatId: 'R1' });
    const second = render(<Inspector {...blocked} />);
    expect(findButton('导入')?.disabled).toBe(true);
    expect(findButton('模板库')?.disabled).toBe(true);
    expect(findButton('导入')?.title).toContain('盲标模式下不可修改共享模板');
    expect(findButton('模板库')?.title).toContain('盲标模式下不可修改共享模板');
    second.unmount();
  });

  it('keeps template draft controls functional without the overflow menu', () => {
    const props = inspectorProps({
      templateDraft: draft,
      canSaveTemplate: true,
    });
    const { unmount } = render(<Inspector {...props} />);

    expect(document.querySelector('button[aria-label="模板操作"]')).toBeNull();
    expect(findButton('导入')).toBeNull();
    expect(findButton('模板库')).toBeNull();
    expect(document.querySelector('.template-card .chip-yellow, .template-card .chip-accent, .template-card .chip-green')?.textContent).toBe('绘轮廓');
    expect(document.querySelector('.draft-source')?.textContent).toBe(draft.sourceImage);
    expect(document.querySelector('.template-preview-empty')?.textContent).toBe('无模板');

    click(findButton('保存模板'));
    click(findButton('短弧'));
    click(findButton('重选'));
    click(findButton('取消'));
    expect(props.onSaveTemplate).toHaveBeenCalledTimes(1);
    expect(props.onToggleDraftArc).toHaveBeenCalledTimes(1);
    expect(props.onRewindDraft).toHaveBeenCalledTimes(1);
    expect(props.onCancelDraft).toHaveBeenCalledTimes(1);
    unmount();
  });

  it('shows the version dropdown only when multiple versions exist', () => {
    const single = render(
      <Inspector
        {...inspectorProps({ activeTemplate: template, variants: [template] })}
      />,
    );
    expect(document.querySelector('.variant-dropdown')).toBeNull();
    single.unmount();

    const versions = [template, { ...template, version: 2, active: false }];
    const props = inspectorProps({
      activeTemplate: template,
      variants: versions,
    });
    const multiple = render(<Inspector {...props} />);
    expect(document.querySelector('.variant-dropdown')).not.toBeNull();
    expect(document.querySelector('.field-label')?.textContent).toBe('模板版本');
    multiple.unmount();
  });
});

describe('Inspector V2 readout section', () => {
  it('renders only the compact empty readout state when nothing is selected', () => {
    const { unmount } = render(<Inspector {...inspectorProps()} />);
    const empty = document.querySelector('.readout-empty');
    expect(empty?.textContent).toBe('未选择标注');
    expect(empty?.getAttribute('title')).toContain('点击画布轮廓');
    expect(document.querySelector('.lambda-value')).toBeNull();
    expect(document.querySelector('.readout-main')).toBeNull();
    expect(document.querySelector('.readout-grid')).toBeNull();
    expect(document.querySelector('.readout-cell')).toBeNull();
    unmount();
  });

  it('renders lambda, percent and unboxed metrics for a selected measurement', () => {
    const props = inspectorProps({
      context,
      selected: 'L3',
      frameStats: {
        recorded: 2,
        measured: 1,
        missing: 1,
        drafts: 1,
        unrecorded: ['L1', 'L2', 'L5', 'S1'],
      },
    });
    const { unmount } = render(<Inspector {...props} />);

    expect(document.querySelector('.readout-empty')).toBeNull();
    expect(document.querySelector('.lambda-value')?.textContent).toBe('×1.050');
    expect(document.querySelector('.lambda-percent')?.textContent).toBe('105.0%');
    const cells = Array.from(document.querySelectorAll('.readout-cell'));
    expect(cells).toHaveLength(3);
    expect(cells.map((cell) => cell.querySelector('.metric-label')?.textContent)).toEqual([
      '角度 θ',
      '面积',
      '边缘贴合',
    ]);
    expect(cells[2].querySelector('.metric-value')?.textContent).toBe('0.87');
    expect(document.querySelector('.readout-card .chip-yellow')?.textContent).toBe(
      'L3 · 草稿',
    );
    unmount();
  });

  it('keeps candidate status, guidance actions and dismiss behavior', () => {
    const props = inspectorProps({
      context,
      selected: 'L3',
      candidate,
      guidance,
    });
    const { unmount } = render(<Inspector {...props} />);

    expect(document.querySelector('.readout-card .chip-accent')?.textContent).toBe(
      '放置中',
    );
    expect(document.querySelector('.guidance-row')?.getAttribute('role')).toBe('status');
    expect(document.querySelector('.guidance-detail')?.textContent).toContain('提升 0.320');
    const apply = findButton('应用');
    const dismiss = document.querySelector<HTMLButtonElement>(
      'button[aria-label="忽略贴合建议"]',
    );
    click(apply);
    click(dismiss);
    expect(props.onApplyGuidance).toHaveBeenCalledTimes(1);
    expect(props.onDismissGuidance).toHaveBeenCalledTimes(1);
    unmount();
  });

  it('shows missing/selected status chips and keeps the compact empty readout', () => {
    const props = inspectorProps({
      context,
      selected: 'L4',
      frameStats: {
        recorded: 2,
        measured: 1,
        missing: 1,
        drafts: 1,
        unrecorded: ['L1', 'L2', 'L5', 'S1'],
      },
    });
    const { unmount } = render(<Inspector {...props} />);
    expect(document.querySelector('.readout-card .chip-muted')?.textContent).toBe(
      'L4 · 缺失 · 已确认',
    );
    expect(document.querySelector('.readout-empty')?.textContent).toBe('未选择标注');
    expect(document.querySelector('.selected-details')?.textContent).toContain(
      'L4 · 缺失记录 · 出视野 · 已确认',
    );
    unmount();
  });
});

describe('Inspector V2 measurements and action bar', () => {
  it('renders compact rows, selection, frame confirm and footer quick actions', () => {
    const props = inspectorProps({
      context,
      selected: 'L3',
      frameStats: {
        recorded: 2,
        measured: 1,
        missing: 1,
        drafts: 1,
        unrecorded: ['L1', 'L2', 'L5', 'S1'],
      },
      canConfirmFrame: true,
      canCarry: true,
      canBatch: true,
    });
    const { unmount } = render(<Inspector {...props} />);

    expect(document.querySelector('.measure-table .empty-row')).toBeNull();
    const rows = Array.from(document.querySelectorAll('.measure-table tbody tr'));
    expect(rows).toHaveLength(2);
    expect(rows[0].className).toContain('is-selected');
    expect(rows[0].querySelector('.row-select')?.getAttribute('aria-label')).toBe(
      '选择 L3 测量',
    );
    expect(rows[1].className).toContain('is-missing');
    expect(rows[1].querySelector('.row-select')?.getAttribute('aria-label')).toBe(
      '选择 L4 缺失记录',
    );
    expect(rows[1].textContent).toContain('出视野');

    click(rows[0].querySelector('.row-select'));
    click(rows[1]);
    expect(props.onSelectMeasurement).toHaveBeenNthCalledWith(1, 'L3');
    expect(props.onSelectMeasurement).toHaveBeenNthCalledWith(2, 'L4');

    const confirmFrame = findButton('整帧确认 (1)');
    click(confirmFrame);
    expect(props.onConfirmFrame).toHaveBeenCalledTimes(1);

    const summary = document.querySelector('.frame-summary');
    expect(summary?.className).toContain('is-incomplete');
    expect(summary?.getAttribute('title')).toContain('未记录：L1、L2、L5、S1');
    click(findButton('沿用'));
    click(findButton('批量'));
    expect(props.onCarryPrevious).toHaveBeenCalledTimes(1);
    expect(props.onBatchApply).toHaveBeenCalledTimes(1);
    unmount();
  });

  it('keeps the empty table row text and complete frame summary semantics', () => {
    const props = inspectorProps({
      context: { ...context, frame_detail: { frame_status: 'confirmed', vertebrae: {}, missing: {} } },
      frameStats: {
        recorded: 6,
        measured: 6,
        missing: 0,
        drafts: 0,
        unrecorded: [],
      },
    });
    const { unmount } = render(<Inspector {...props} />);
    expect(document.querySelector('.measure-table .empty-row')?.textContent).toBe(
      '暂无标注',
    );
    expect(document.querySelector('.frame-summary')?.textContent).toContain('已记录 6/6');
    expect(document.querySelector('.frame-summary')?.className).toContain('is-complete');
    unmount();
  });

  it('shows a restrained mismatch warning in selected details', () => {
    const newerTemplate = { ...template, version: 2, source_image: 'D:/data/0001/high/f2.jpg' };
    const props = inspectorProps({
      context: {
        ...context,
        templates: { L3: [newerTemplate] },
      },
      selected: 'L3',
      activeTemplate: newerTemplate,
      variants: [newerTemplate],
      templateChoices: { L3: { source_image: newerTemplate.source_image, version: 2 } },
      frameStats: {
        recorded: 2,
        measured: 1,
        missing: 1,
        drafts: 1,
        unrecorded: ['L1', 'L2', 'L5', 'S1'],
      },
    });
    const { unmount } = render(<Inspector {...props} />);
    const warning = document.querySelector('.selected-details .detail-warning');
    expect(warning).not.toBeNull();
    expect(warning?.textContent).toContain('不一致');
    unmount();
  });

  it('keeps all six sticky action buttons, callbacks, disabled logic and save-draft reason', () => {
    const props = inspectorProps({
      canSaveDraft: true,
      canConfirm: true,
      canEdit: true,
      canFlip: true,
      canMissing: true,
      canDelete: true,
    });
    const { unmount } = render(<Inspector {...props} />);
    const inspector = document.querySelector('.inspector');
    expect(inspector?.lastElementChild?.classList.contains('inspector-actions')).toBe(
      true,
    );
    const actionButtons = Array.from(
      document.querySelectorAll<HTMLButtonElement>('.inspector-actions .action-btn'),
    );
    expect(actionButtons).toHaveLength(6);
    expect(actionButtons.map((button) => button.textContent?.trim())).toEqual([
      '保存草稿',
      '确认',
      '编辑',
      '翻转',
      '缺失',
      '删除',
    ]);
    expect(actionButtons[1].className).toContain('btn-primary');

    click(findButton('保存草稿'));
    click(findButton('确认'));
    click(findButton('编辑'));
    click(findButton('翻转'));
    click(findButton('缺失'));
    click(findButton('删除'));
    expect(props.onSaveDraft).toHaveBeenCalledTimes(1);
    expect(props.onConfirm).toHaveBeenCalledTimes(1);
    expect(props.onEditSelected).toHaveBeenCalledTimes(1);
    expect(props.onFlip).toHaveBeenCalledTimes(1);
    expect(props.onMissing).toHaveBeenCalledTimes(1);
    expect(props.onDelete).toHaveBeenCalledTimes(1);
    unmount();

    const reason = '该椎体已有已确认记录，不能保存为草稿';
    const blocked = inspectorProps({ saveDraftDisabledReason: reason });
    const second = render(<Inspector {...blocked} />);
    const saveDraft = findButton('保存草稿');
    expect(saveDraft?.disabled).toBe(true);
    expect(saveDraft?.getAttribute('title')).toBe(reason);
    expect(findButton('确认')?.disabled).toBe(true);
    expect(document.querySelectorAll('.inspector-actions .action-btn')).toHaveLength(6);
    second.unmount();
  });
});
