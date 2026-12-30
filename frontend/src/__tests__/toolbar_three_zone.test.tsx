import { afterEach, describe, expect, it, vi } from 'vitest';
import { Toolbar } from '../components/Toolbar';
import { click, findButton, render } from './test_utils';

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

function draftToolbarProps() {
  return {
    ...toolbarProps(),
    templateDraft: {
      vertebra: 'L3' as const,
      sourceImage: 'high/f1.jpg',
      contour: [],
      closed: false,
      arcStart: null,
      arcEnd: null,
      arcLong: true,
      sign: 1,
      stage: 'ready' as const,
      editingSource: 'high/f1.jpg',
    },
    canSaveTemplate: true,
    canToggleArcLong: true,
  };
}

afterEach(() => {
  document.body.innerHTML = '';
  vi.restoreAllMocks();
});

describe('Toolbar three-zone layout', () => {
  it('renders left, center and right semantic zones in DOM order', () => {
    const props = { ...toolbarProps(), canSaveDraft: true, canConfirm: true };
    const { unmount } = render(<Toolbar {...props} />);
    const toolbar = document.querySelector<HTMLElement>('.toolbar')!;
    const left = toolbar.querySelector<HTMLElement>('.toolbar-left-zone')!;
    const center = toolbar.querySelector<HTMLElement>('.toolbar-center-zone')!;
    const right = toolbar.querySelector<HTMLElement>('.toolbar-right-zone')!;

    expect(left).not.toBeNull();
    expect(center).not.toBeNull();
    expect(right).not.toBeNull();
    expect(Array.from(toolbar.children).map((child) => child.className)).toEqual([
      'toolbar-zone toolbar-left-zone',
      'toolbar-zone toolbar-center-zone',
      'toolbar-zone toolbar-right-zone',
    ]);
    expect(
      left.compareDocumentPosition(center) & Node.DOCUMENT_POSITION_FOLLOWING,
    ).toBeTruthy();
    expect(
      center.compareDocumentPosition(right) & Node.DOCUMENT_POSITION_FOLLOWING,
    ).toBeTruthy();
    expect(toolbar.querySelector('.toolbar-spacer')).toBeNull();

    expect(left.querySelectorAll('.vertebra-group .seg-btn')).toHaveLength(6);
    expect(left.querySelector('[aria-label="活动椎体"]')).not.toBeNull();

    const scroll = center.querySelector<HTMLElement>('.toolbar-center-scroll');
    expect(scroll).not.toBeNull();
    expect(scroll?.getAttribute('role')).toBe('region');
    expect(scroll?.getAttribute('aria-label')).toBeTruthy();
    expect(scroll?.querySelector('.toolbar-center-track')).not.toBeNull();
    expect(center.querySelectorAll('.toolbar-center-scroll .tool-divider')).toHaveLength(2);
    expect(center.querySelector('button[aria-label="向左滚动工具栏"]')).toBeNull();
    expect(center.querySelector('button[aria-label="向右滚动工具栏"]')).toBeNull();

    expect(center.querySelector('[aria-label="模板操作"]')).not.toBeNull();
    expect(center.querySelector('[aria-label="视图"]')).not.toBeNull();
    expect(center.querySelector('[aria-label="缩放"]')).not.toBeNull();
    expect(center.querySelectorAll('.tool-divider')).toHaveLength(2);

    expect(findButton('放置模板', center)).not.toBeNull();
    expect(center.querySelector('button[aria-label="新建模板"]')).not.toBeNull();
    expect(center.querySelector('button[aria-label="翻转方向"]')).not.toBeNull();
    expect(center.querySelector('button[aria-label="反色显示"]')).not.toBeNull();
    expect(center.querySelector('button[aria-label="显示已有标注"]')).not.toBeNull();
    expect(center.querySelector('button[aria-label="十字参考线"]')).not.toBeNull();
    expect(center.querySelector('button[aria-label="上一帧轮廓"]')).not.toBeNull();
    expect(center.querySelector('[aria-label="轮廓标签显示"]')).not.toBeNull();
    expect(center.querySelector('[aria-label="图像处理模式"]')).not.toBeNull();
    expect(center.querySelector('button[aria-label="缩小"]')).not.toBeNull();
    expect(center.querySelector('button[aria-label="放大"]')).not.toBeNull();
    expect(center.querySelector('.toolbar-fit-btn')).not.toBeNull();
    expect(findButton('1:1', center)).not.toBeNull();

    expect(right.querySelector('[aria-label="标注操作"]')).not.toBeNull();
    expect(findButton('保存草稿', right)).not.toBeNull();
    expect(findButton('确认', right)).not.toBeNull();
    expect(right.querySelector('button[aria-label="标记缺失"]')).not.toBeNull();
    expect(right.querySelector('button[aria-label="删除选中标注"]')).not.toBeNull();
    expect(findButton('保存草稿', right)?.querySelector('.btn-label')?.textContent).toBe(
      '保存草稿',
    );
    const primaryButtons = Array.from(
      toolbar.querySelectorAll<HTMLButtonElement>('.btn-primary'),
    );
    expect(primaryButtons).toHaveLength(1);
    expect(primaryButtons[0].textContent).toContain('确认');

    const buttons = Array.from(toolbar.querySelectorAll<HTMLButtonElement>('button'));
    for (const button of buttons) {
      const name = button.getAttribute('aria-label') || button.textContent?.trim();
      expect(name).toBeTruthy();
      expect(button.getAttribute('title')).toBeTruthy();
    }

    click(findButton('放置模板', center));
    click(findButton('保存草稿', right));
    click(findButton('确认', right));
    click(right.querySelector('button[aria-label="标记缺失"]'));
    expect(props.onPlaceTemplate).toHaveBeenCalledTimes(1);
    expect(props.onSaveDraft).toHaveBeenCalledTimes(1);
    expect(props.onConfirm).toHaveBeenCalledTimes(1);
    expect(props.onMissing).toHaveBeenCalledTimes(1);
    unmount();
  });

  it('keeps template draft actions in the right zone and editing tools in the center', () => {
    const props = draftToolbarProps();
    const { unmount } = render(<Toolbar {...props} />);
    const center = document.querySelector<HTMLElement>('.toolbar-center-zone')!;
    const right = document.querySelector<HTMLElement>('.toolbar-right-zone')!;

    expect(center.querySelector('.tool-mode-chip')?.textContent).toContain('模板编辑');
    const arcButton = center.querySelector<HTMLButtonElement>('.toolbar-arc-btn');
    expect(arcButton?.textContent).toContain('长弧');
    expect(arcButton?.getAttribute('title')).toContain('切换上终板长短弧');

    expect(right.querySelector('[aria-label="模板保存"]')).not.toBeNull();
    expect(findButton('保存草稿', right)).toBeNull();
    expect(findButton('确认', right)).toBeNull();
    expect(findButton('保存模板', right)).not.toBeNull();
    expect(right.querySelector('button[title="取消模板编辑（Esc）"]')).not.toBeNull();
    expect(right.querySelector('button[title="取消模板编辑（Esc）"]')?.textContent).toContain(
      '取消',
    );

    const primaryButtons = Array.from(
      right.querySelectorAll<HTMLButtonElement>('.btn-primary'),
    );
    expect(primaryButtons).toHaveLength(1);
    expect(primaryButtons[0].textContent).toContain('保存模板');

    click(findButton('保存模板', right));
    click(right.querySelector('button[title="取消模板编辑（Esc）"]'));
    click(arcButton);
    expect(props.onSaveTemplate).toHaveBeenCalledTimes(1);
    expect(props.onCancelDraft).toHaveBeenCalledTimes(1);
    expect(props.onToggleArcLong).toHaveBeenCalledTimes(1);
    unmount();
  });
});
