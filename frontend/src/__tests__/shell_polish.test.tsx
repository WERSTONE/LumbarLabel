import { act } from 'react';
import { afterEach, describe, expect, it, vi } from 'vitest';
import { ActionMenu, type ActionMenuItem } from '../components/ActionMenu';
import { CommandPalette, type CommandAction } from '../components/CommandPalette';
import { Inspector } from '../components/Inspector';
import { Sidebar } from '../components/Sidebar';
import { Titlebar } from '../components/Titlebar';
import { Toolbar } from '../components/Toolbar';
import type { FrameInfo, SeriesInfo, SubjectSummary, Vertebra } from '../api/types';
import { click, findButton, flush, nextFrame, pressKey, render } from './test_utils';

function items(onSelect: (id: string) => void): ActionMenuItem[] {
  return [
    { id: 'first', label: '第一项', icon: 'settings', onSelect: () => onSelect('first') },
    {
      id: 'disabled',
      label: '禁用项',
      icon: 'archive',
      disabled: true,
      onSelect: () => onSelect('disabled'),
    },
    {
      id: 'third',
      label: '第三项',
      icon: 'history',
      shortcut: 'F1',
      separatorBefore: true,
      onSelect: () => onSelect('third'),
    },
  ];
}

function MenuHarness({ onSelect }: { onSelect: (id: string) => void }) {
  return (
    <ActionMenu
      ariaLabel="测试工具"
      label="工具"
      icon="more"
      items={items(onSelect)}
    />
  );
}

function inspectorProps(repeatId: string | null = null) {
  return {
    context: null,
    vertebra: 'L3' as const,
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
    repeatId,
  };
}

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

const subjects: SubjectSummary[] = [
  { name: '0001', path: 'D:/data/0001', series: [{ name: 'high', kind: 'high_dose', count: 3 }], total_images: 3 },
];
const seriesList: SeriesInfo[] = [
  { name: 'high', kind: 'high_dose', count: 3 },
];
const frames: FrameInfo[] = [
  { name: 'f1.jpg', stem: 'f1', status: 'confirmed', ai_drafts: 0 },
  { name: 'f2.jpg', stem: 'f2', status: 'draft', ai_drafts: 1 },
];

afterEach(() => {
  document.body.innerHTML = '';
  vi.restoreAllMocks();
});

describe('ActionMenu accessibility and positioning', () => {
  it('exposes menu-button semantics and full keyboard navigation with focus return', () => {
    const onSelect = vi.fn();
    const { unmount } = render(<MenuHarness onSelect={onSelect} />);
    const trigger = document.querySelector<HTMLButtonElement>(
      'button[aria-haspopup="menu"]',
    );
    expect(trigger).not.toBeNull();
    expect(trigger?.getAttribute('aria-expanded')).toBe('false');
    expect(trigger?.hasAttribute('data-no-drag')).toBe(true);

    click(trigger);
    expect(trigger?.getAttribute('aria-expanded')).toBe('true');
    const menu = document.querySelector<HTMLElement>('[role="menu"]');
    expect(menu).not.toBeNull();
    expect(menu?.parentElement).toBe(document.body);
    expect(trigger?.getAttribute('aria-controls')).toBe(menu?.id);
    expect(document.querySelectorAll('[role="menuitem"]')).toHaveLength(3);
    expect(document.querySelector('[role="separator"]')).not.toBeNull();

    const menuItems = () =>
      Array.from(document.querySelectorAll<HTMLButtonElement>('[role="menuitem"]'));
    expect(document.activeElement).toBe(menuItems()[0]);
    expect(menuItems()[1].getAttribute('aria-disabled')).toBe('true');

    pressKey('ArrowDown', menuItems()[0]);
    expect(document.activeElement).toBe(menuItems()[2]);
    pressKey('ArrowDown', menuItems()[2]);
    expect(document.activeElement).toBe(menuItems()[0]);
    pressKey('End', menuItems()[0]);
    expect(document.activeElement).toBe(menuItems()[2]);
    pressKey('Home', menuItems()[2]);
    expect(document.activeElement).toBe(menuItems()[0]);
    pressKey(' ', menuItems()[0]);
    expect(onSelect).toHaveBeenCalledWith('first');
    expect(document.querySelector('[role="menu"]')).toBeNull();
    expect(document.activeElement).toBe(trigger);

    click(trigger);
    pressKey('ArrowUp', document.activeElement as HTMLElement);
    expect(document.activeElement).toBe(menuItems()[2]);
    pressKey('Enter', document.activeElement as HTMLElement);
    expect(onSelect).toHaveBeenCalledWith('third');
    expect(document.activeElement).toBe(trigger);

    click(trigger);
    pressKey('Escape', document.activeElement as HTMLElement);
    expect(document.querySelector('[role="menu"]')).toBeNull();
    expect(document.activeElement).toBe(trigger);

    click(trigger);
    pressKey('Tab', document.activeElement as HTMLElement);
    expect(document.querySelector('[role="menu"]')).toBeNull();
    expect(document.activeElement).toBe(trigger);

    click(trigger);
    act(() => {
      document.body.dispatchEvent(
        new MouseEvent('pointerdown', { bubbles: true, cancelable: true }),
      );
    });
    expect(document.querySelector('[role="menu"]')).toBeNull();
    unmount();
  });

  it('flips above the trigger when below-space is insufficient', () => {
    const onSelect = vi.fn();
    const { unmount } = render(<MenuHarness onSelect={onSelect} />);
    const trigger = document.querySelector<HTMLButtonElement>(
      'button[aria-haspopup="menu"]',
    )!;
    vi.spyOn(trigger, 'getBoundingClientRect').mockReturnValue({
      x: 900,
      y: 540,
      left: 900,
      right: 960,
      top: 540,
      bottom: 566,
      width: 60,
      height: 26,
      toJSON: () => ({}),
    } as DOMRect);
    const originalHeight = window.innerHeight;
    Object.defineProperty(window, 'innerHeight', {
      configurable: true,
      value: 640,
    });
    click(trigger);
    const menu = document.querySelector<HTMLElement>('[role="menu"]');
    expect(menu?.dataset.placement).toBe('above');
    expect(Number.parseFloat(menu?.style.top ?? '0')).toBeLessThan(540);
    Object.defineProperty(window, 'innerHeight', {
      configurable: true,
      value: originalHeight,
    });
    unmount();
  });
});

describe('Titlebar entry reduction', () => {
  it('keeps primary actions visible and moves low-frequency tools into a menu', () => {
    const handlers = {
      onUndo: vi.fn(),
      onRedo: vi.fn(),
      onOpenRepeats: vi.fn(),
      onOpenReviewQueue: vi.fn(),
      onOpenExport: vi.fn(),
      onOpenQc: vi.fn(),
      onOpenCurves: vi.fn(),
      onOpenHistory: vi.fn(),
      onOpenBackup: vi.fn(),
      onOpenSettings: vi.fn(),
      onOpenShortcuts: vi.fn(),
    };
    const { unmount } = render(
      <Titlebar
        contextText="0001 · high · f2"
        status="draft"
        repeatActive="R1"
        canUndo
        canRedo
        undoLabel="保存 L3"
        redoLabel="删除 L4"
        reviewCount={12}
        backupIssueCount={3}
        exportDisabled
        exportDisabledReason="盲标模式下不可导出主标注，请先退出盲标"
        {...handlers}
      />,
    );

    expect(document.querySelector('.titlebar-context')?.textContent).toBe(
      '0001 · high · f2',
    );
    expect(findButton('撤销')?.disabled).toBe(false);
    expect(findButton('重做')?.disabled).toBe(false);
    expect(findButton('盲标 R1')).not.toBeNull();
    const queue = document.querySelector<HTMLButtonElement>(
      'button[aria-label="待复核队列（12 条）"]',
    );
    expect(queue?.querySelector('.titlebar-badge')?.textContent).toBe('12');

    const exportButton = document.querySelector<HTMLButtonElement>(
      'button[aria-label="导出结果"]',
    );
    expect(exportButton?.disabled).toBe(true);
    expect(exportButton?.getAttribute('title')).toBe(
      '盲标模式下不可导出主标注，请先退出盲标',
    );
    expect(document.querySelector('.titlebar-status')?.textContent).toContain('草稿');

    expect(document.querySelector('button[aria-label="可疑帧检查"]')).toBeNull();
    const trigger = document.querySelector<HTMLButtonElement>(
      'button[aria-haspopup="menu"]',
    );
    expect(trigger).not.toBeNull();
    expect(trigger?.querySelector('.titlebar-badge-alert')?.textContent).toBe('3');
    click(trigger);
    const menuItems = Array.from(
      document.querySelectorAll<HTMLButtonElement>('[role="menuitem"]'),
    );
    expect(menuItems.map((item) => item.textContent)).toEqual([
      expect.stringContaining('可疑帧检查'),
      expect.stringContaining('角度曲线'),
      expect.stringContaining('操作历史'),
      expect.stringContaining('备份与恢复'),
      expect.stringContaining('设置'),
      expect.stringContaining('快捷键帮助'),
    ]);
    const backupItem = document.querySelector<HTMLButtonElement>(
      '[role="menuitem"][aria-label="备份与恢复（3 条提示）"]',
    );
    expect(backupItem?.textContent).toContain('3 条提示');

    click(menuItems[0]);
    expect(handlers.onOpenQc).toHaveBeenCalledTimes(1);
    expect(document.querySelector('[role="menu"]')).toBeNull();
    unmount();
  });

  it('omits the tools button when no low-frequency handlers exist', () => {
    const { unmount } = render(
      <Titlebar
        contextText="0001"
        canUndo
        canRedo
        onUndo={vi.fn()}
        onRedo={vi.fn()}
        onOpenRepeats={vi.fn()}
        onOpenReviewQueue={vi.fn()}
        onOpenExport={vi.fn()}
      />,
    );
    expect(document.querySelector('button[aria-haspopup="menu"]')).toBeNull();
    expect(findButton('撤销')).not.toBeNull();
    expect(findButton('重做')).not.toBeNull();
    unmount();
  });

  it('shows only provided low-frequency items in the tools menu', () => {
    const { unmount } = render(
      <Titlebar contextText="0001" onOpenSettings={vi.fn()} onOpenBackup={vi.fn()} />,
    );
    click(document.querySelector('button[aria-haspopup="menu"]'));
    const labels = Array.from(
      document.querySelectorAll<HTMLButtonElement>('[role="menuitem"]'),
    ).map((item) => item.textContent ?? '');
    expect(labels).toHaveLength(2);
    expect(labels[0]).toContain('备份与恢复');
    expect(labels[1]).toContain('设置');
    unmount();
  });
});

describe('CommandPalette polish', () => {
  it('truncates long labels with tooltips and keeps autofocus and concise footer', async () => {
    const action: CommandAction = {
      id: 'long',
      group: '导航',
      label: '一个非常非常长的命令名称用于验证长标题不会撑破命令面板布局',
      hint: '快捷键提示',
      run: vi.fn(),
    };
    const { unmount } = render(
      <CommandPalette actions={[action]} onClose={vi.fn()} />,
    );
    await flush(4);
    await nextFrame();
    const input = document.querySelector<HTMLInputElement>(
      'input[aria-label="搜索命令"]',
    );
    expect(document.activeElement).toBe(input);
    const option = document.querySelector<HTMLButtonElement>('[role="option"]');
    expect(option?.getAttribute('title')).toBe(`${action.label} · ${action.hint}`);
    expect(document.querySelector('.command-option-label')?.textContent).toBe(
      action.label,
    );
    expect(document.querySelector('.command-footer')?.textContent).toContain('Enter');
    expect(document.querySelectorAll('.command-footer kbd')).toHaveLength(3);
    unmount();
  });
});

describe('Sidebar skeleton and compact empty states', () => {
  const baseProps = {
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

  it('renders aria-busy skeleton rows while subjects, series and frames load', () => {
    const { unmount } = render(
      <Sidebar {...baseProps} loadingSubjects loadingFrames />,
    );
    expect(document.querySelector('.sidebar')?.getAttribute('aria-busy')).toBe('true');
    expect(document.querySelectorAll('.skeleton-row-field')).toHaveLength(1);
    expect(document.querySelectorAll('.skeleton-row-series')).toHaveLength(3);
    expect(document.querySelectorAll('.skeleton-frame-row').length).toBeGreaterThan(0);
    expect(document.querySelectorAll('[aria-busy="true"]').length).toBeGreaterThanOrEqual(3);
    expect(document.body.textContent).not.toContain('载入中');
    unmount();
  });

  it('shows compact empty states and keeps frame selection rows accessible', () => {
    const first = render(<Sidebar {...baseProps} />);
    expect(document.body.textContent).toContain('暂无对象');
    expect(document.body.textContent).toContain('暂无序列');
    expect(document.body.textContent).toContain('暂无帧');
    first.unmount();

    const onSelectFrame = vi.fn();
    const second = render(
      <Sidebar
        {...baseProps}
        subjects={subjects}
        subject="0001"
        seriesList={seriesList}
        series="high"
        frames={frames}
        currentFrame="f1.jpg"
        onSelectFrame={onSelectFrame}
      />,
    );
    const active = document.querySelector<HTMLButtonElement>('.frame-row.is-active');
    expect(active?.getAttribute('aria-current')).toBe('true');
    expect(active?.textContent).toContain('f1');
    const seriesRow = document.querySelector<HTMLButtonElement>('.series-row.is-active');
    expect(seriesRow?.getAttribute('aria-pressed')).toBe('true');
    click(document.querySelector('button[aria-label="选择对象"]'));
    expect(document.querySelector('[role="listbox"]')).not.toBeNull();
    second.unmount();
  });
});

describe('Toolbar and Inspector polish invariants', () => {
  it('gives every toolbar button an accessible name and title', () => {
    const { unmount } = render(<Toolbar {...toolbarProps()} />);
    expect(document.querySelectorAll('.tool-divider')).toHaveLength(2);
    const buttons = Array.from(document.querySelectorAll<HTMLButtonElement>('.toolbar button'));
    expect(buttons.length).toBeGreaterThan(0);
    for (const button of buttons) {
      const name = button.getAttribute('aria-label') || button.textContent?.trim();
      expect(name).toBeTruthy();
      expect(button.getAttribute('title')).toBeTruthy();
    }
    expect(document.querySelector('.toolbar-place-btn .btn-label')?.textContent).toBe(
      '放置模板',
    );
    expect(document.querySelector('.toolbar-fit-btn')?.getAttribute('aria-label')).toBe(
      '适合窗口',
    );
    unmount();
  });

  it('keeps Inspector card order, compact empty states and sticky action bar structure', () => {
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
    expect(document.querySelector('.template-preview-empty')?.textContent).toBe('无模板');
    const emptyReadout = document.querySelector('.readout-empty');
    expect(emptyReadout?.textContent).toBe('未选择标注');
    expect(emptyReadout?.getAttribute('title')).toContain('点击画布轮廓');
    expect(document.querySelector('.measure-table .empty-row')?.textContent).toBe(
      '暂无标注',
    );
    expect(findButton('导入')).not.toBeNull();
    expect(findButton('模板库')).not.toBeNull();
    expect(findButton('保存草稿')).not.toBeNull();
    expect(findButton('确认')).not.toBeNull();
    const inspector = document.querySelector('.inspector');
    expect(inspector?.lastElementChild?.classList.contains('inspector-actions')).toBe(
      true,
    );
    expect(document.querySelectorAll('.inspector-actions .action-btn')).toHaveLength(6);
    unmount();
  });
});
