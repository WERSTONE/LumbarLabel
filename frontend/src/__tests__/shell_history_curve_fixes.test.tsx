import { act } from 'react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import type {
  CurveFramePoint,
  CurveMeasurementPoint,
  CurvesResponse,
  HistoryLogResponse,
  QCSettingsResponse,
  QCResponse,
} from '../api/types';
import { CurveDashboardDialog } from '../components/CurveDashboardDialog';
import { HistoryDialog } from '../components/HistoryDialog';
import { Inspector } from '../components/Inspector';
import { QcDialog } from '../components/QcDialog';
import { Toolbar } from '../components/Toolbar';
import {
  click,
  findButton,
  findButtonContaining,
  flush,
  pressKey,
  render,
} from './test_utils';

const api = vi.hoisted(() => ({
  fetchCurves: vi.fn(),
  fetchQcSettings: vi.fn(),
  updateQcSettings: vi.fn(),
  ignoreQcIssue: vi.fn(),
  clearIgnoredQcIssues: vi.fn(),
  fetchHistoryLog: vi.fn(),
  jumpHistory: vi.fn(),
}));

vi.mock('../api/client', () => ({
  ...api,
  safeErrorMessage: (error: unknown) =>
    error instanceof Error ? error.message : String(error),
}));

function measure(
  angle: number,
  lam: number,
  reviewState: CurveMeasurementPoint['review_state'] = 'confirmed',
): CurveMeasurementPoint {
  return {
    angle_deg: angle,
    lam,
    centroid: [100, 120],
    area_px2: 4200,
    review_state: reviewState,
  };
}

const curveFrames: CurveFramePoint[] = [
  {
    index: 1,
    frame: 'f001.jpg',
    stem: 'f001',
    status: 'confirmed',
    recorded: 2,
    missing: [],
    measurements: {
      L1: measure(12, 0.9),
      L2: measure(14, 0.92),
    },
  },
  {
    index: 2,
    frame: 'f002.jpg',
    stem: 'f002',
    status: 'draft',
    recorded: 1,
    missing: ['L2'],
    measurements: {
      L1: measure(13.5, 0.91, 'draft'),
    },
  },
];

const curvesResponse: CurvesResponse = {
  subject: '0001',
  series: 'sagittal',
  repeat: null,
  vertebrae: ['L1', 'L2'],
  frames: curveFrames,
  issues: [
    {
      series: 'sagittal',
      frame: 'f002.jpg',
      vertebra: 'L1',
      kind: 'low_edge_score',
      value: 0.42,
      reference: 'edge>=0.5',
      message: 'edge>=0.5',
    },
  ],
  thresholds: {
    angle_threshold: 10,
    shift_ratio: 0.2,
    lam_ratio: 0.15,
    edge_threshold: 0.5,
  },
};

const qcIssue = {
  series: 'high',
  frame: 'f1.jpg',
  vertebra: 'L3',
  kind: 'angle_jump',
  value: 12.3,
  reference: 'angle>=10',
  message: '角度跳变',
};

const qcResponse: QCResponse = {
  subject: '0001',
  count: 1,
  total: 1,
  ignored_count: 0,
  issues: [qcIssue],
};

const ignoredEntry = {
  series: 'high',
  frame: 'f1.jpg',
  vertebra: 'L3',
  kind: 'angle_jump',
  note: '',
  created_at: '2025-01-02T03:04:05Z',
};

const qcSettings: QCSettingsResponse = {
  subject: '0001',
  thresholds: {
    angle_threshold: 10,
    shift_ratio: 0.2,
    lam_ratio: 0.15,
    edge_threshold: 0.5,
  },
  ignored: [],
};

const historyLog: HistoryLogResponse = {
  subject: '0001',
  can_undo: true,
  can_redo: true,
  undo_label: '保存 L3',
  redo_label: '删除 L4',
  undo_count: 2,
  redo_count: 2,
  position: 2,
  entries: [
    {
      index: 0,
      label: '保存 L2',
      created_at: '2025-01-02T03:04:05Z',
      state: 'applied',
      series: '高剂量X线',
      frame: 'R01.jpg',
    },
    {
      index: 1,
      label: '保存 L3',
      created_at: '2025-01-02T03:05:05Z',
      state: 'applied',
      series: null,
      frame: 'R02.jpg',
    },
    {
      index: 2,
      label: '删除 L4',
      created_at: '',
      state: 'undone',
      series: '高剂量X线',
      frame: null,
    },
    {
      index: 3,
      label: '新增 L5',
      created_at: '2025-01-02T03:06:05Z',
      state: 'undone',
    },
  ],
};

const frameStats = {
  recorded: 0,
  measured: 0,
  missing: 0,
  drafts: 0,
  unrecorded: ['L1', 'L2', 'L3', 'L4', 'L5', 'S1'] as Array<
    'L1' | 'L2' | 'L3' | 'L4' | 'L5' | 'S1'
  >,
};

function inspectorProps() {
  return {
    context: null,
    vertebra: 'L3' as const,
    selected: null,
    candidate: null,
    activeTemplate: null,
    variants: [],
    templateChoice: null,
    frameStats,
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

beforeEach(() => {
  vi.resetAllMocks();
  document.body.innerHTML = '';
});

afterEach(() => {
  document.body.innerHTML = '';
});

describe('curve point hit areas and keyboard access', () => {
  it('renders accessible point hit targets, focus info and keyboard jumping', async () => {
    api.fetchCurves.mockResolvedValue(curvesResponse);
    const onJump = vi.fn();
    const onClose = vi.fn();
    const { unmount } = render(
      <CurveDashboardDialog
        subject="0001"
        series="sagittal"
        seriesList={[{ name: 'sagittal', count: 2 }]}
        onClose={onClose}
        onJump={onJump}
      />,
    );
    await flush();

    const groups = document.querySelectorAll<SVGGElement>('.curve-point-group');
    expect(groups.length).toBe(3);
    const hits = document.querySelectorAll<SVGCircleElement>('.curve-point-hit');
    expect(hits.length).toBe(3);
    expect(Number(hits[0].getAttribute('r'))).toBeGreaterThanOrEqual(10);
    expect(Number(hits[0].getAttribute('r'))).toBeLessThanOrEqual(12);

    expect(groups[0].getAttribute('tabindex')).toBe('0');
    expect(groups[0].getAttribute('role')).toBe('button');
    const aria = groups[0].getAttribute('aria-label') ?? '';
    expect(aria).toContain('f001.jpg');
    expect(aria).toContain('L1');
    expect(aria).toContain('角度');
    expect(aria).toContain('已确认');
    expect(aria).toContain('质控疑点：无');

    const issueGroup = Array.from(groups).find((group) =>
      (group.getAttribute('aria-label') ?? '').includes('f002.jpg'),
    );
    expect(issueGroup?.getAttribute('aria-label')).toContain('质控疑点：边缘贴合低');

    act(() => {
      groups[0].focus();
    });
    expect(document.querySelector('.curve-hover-info')?.textContent).toContain(
      'f001.jpg · L1 · 12.0° · 已确认',
    );

    pressKey('Enter', groups[0]);
    expect(onJump).toHaveBeenCalledWith('sagittal', 'f001.jpg', 'L1');
    expect(onClose).toHaveBeenCalledTimes(1);

    onJump.mockClear();
    pressKey(' ', groups[1]);
    expect(onJump).toHaveBeenCalledWith('sagittal', 'f002.jpg', 'L1');

    onJump.mockClear();
    click(document.querySelector('.curve-qc-marker'));
    expect(onJump).toHaveBeenCalledWith('sagittal', 'f002.jpg', 'L1');
    unmount();
  });
});

describe('history context and confirmation flow', () => {
  it('displays entry series/frame context and omits missing values', async () => {
    api.fetchHistoryLog.mockResolvedValue(historyLog);
    const { unmount } = render(
      <HistoryDialog subject="0001" onClose={vi.fn()} />,
    );
    await flush();
    const contexts = Array.from(
      document.querySelectorAll<HTMLElement>('.history-entry-context'),
    ).map((element) => element.textContent?.trim());
    expect(contexts).toContain('高剂量X线 · R01.jpg');
    expect(contexts).toContain('R02.jpg');
    expect(contexts).toContain('高剂量X线');
    expect(contexts).toHaveLength(3);
    unmount();
  });

  it('cancels multi-step jumps safely and confirms them explicitly', async () => {
    api.fetchHistoryLog
      .mockResolvedValueOnce(historyLog)
      .mockResolvedValueOnce({ ...historyLog, position: 0 })
      .mockResolvedValueOnce({ ...historyLog, position: 0 });
    api.jumpHistory.mockResolvedValue({
      ok: true,
      subject: '0001',
      action: 'jump',
      history: { can_undo: false, can_redo: true },
    });
    const { unmount } = render(
      <HistoryDialog subject="0001" onClose={vi.fn()} onJumped={vi.fn()} />,
    );
    await flush();

    click(findButtonContaining('回到初始状态'));
    expect(document.body.textContent).toContain('回到初始状态？');
    expect(document.body.textContent).toContain('将撤回 2 步');
    expect(document.body.textContent).toContain('初始状态');
    expect(document.body.textContent).toContain('之后仍可通过重做恢复');
    click(findButton('取消'));
    expect(api.jumpHistory).not.toHaveBeenCalled();
    expect(document.body.textContent).not.toContain('将撤回 2 步');

    click(findButtonContaining('回到初始状态'));
    click(findButton('确认撤回'));
    await flush(4);
    expect(api.jumpHistory).toHaveBeenCalledWith('0001', 0);
    unmount();
  });

  it('jumps a single step without confirmation', async () => {
    api.fetchHistoryLog
      .mockResolvedValueOnce(historyLog)
      .mockResolvedValueOnce({ ...historyLog, position: 1 });
    api.jumpHistory.mockResolvedValue({
      ok: true,
      subject: '0001',
      action: 'jump',
      history: { can_undo: true, can_redo: true },
    });
    const { unmount } = render(
      <HistoryDialog subject="0001" onClose={vi.fn()} />,
    );
    await flush();
    click(findButton('恢复到此状态：保存 L2'));
    expect(document.body.textContent).not.toContain('撤回多个历史步骤');
    expect(api.jumpHistory).toHaveBeenCalledWith('0001', 1);
    await flush(4);
    unmount();
  });
});

describe('QC ignored list and notice lifecycle', () => {
  it('shows ignored entries with details and empty state', async () => {
    api.fetchQcSettings.mockResolvedValue({
      ...qcSettings,
      ignored: [ignoredEntry],
    });
    const { unmount } = render(
      <QcDialog
        subject="0001"
        loadIssues={vi.fn(async () => qcResponse)}
        onJump={vi.fn()}
        onClose={vi.fn()}
      />,
    );
    await flush();
    click(findButton('规则设置'));
    await flush();
    expect(document.querySelector('.qc-ignored-list')?.textContent).toContain(
      'high · f1.jpg · L3 · 角度跳变',
    );
    expect(document.querySelector('.qc-ignored-time')?.textContent).not.toBe('—');
    unmount();
  });

  it('clears old ignore notices after clearing or saving rules', async () => {
    const settingsWithIgnored = { ...qcSettings, ignored: [ignoredEntry] };
    api.fetchQcSettings.mockResolvedValue(qcSettings);
    api.ignoreQcIssue.mockResolvedValue(settingsWithIgnored);
    api.clearIgnoredQcIssues.mockResolvedValue(qcSettings);
    api.updateQcSettings.mockResolvedValue(qcSettings);
    const loadIssues = vi.fn(async () => qcResponse);
    const { unmount } = render(
      <QcDialog
        subject="0001"
        loadIssues={loadIssues}
        onJump={vi.fn()}
        onClose={vi.fn()}
      />,
    );
    await flush();
    click(findButton('规则设置'));
    await flush();
    expect(document.body.textContent).toContain('暂无忽略条目');

    click(findButton('忽略'));
    await flush(4);
    expect(document.body.textContent).toContain('已忽略 high · f1.jpg · L3 · 角度跳变');
    expect(document.querySelector('.qc-ignored-list')?.textContent).toContain(
      'high · f1.jpg · L3 · 角度跳变',
    );

    click(findButton('保存规则'));
    await flush(4);
    expect(document.body.textContent).toContain('已保存规则');
    expect(document.body.textContent).not.toContain('已忽略 high · f1.jpg · L3 · 角度跳变');

    click(findButton('忽略'));
    await flush(4);
    expect(document.body.textContent).toContain('已忽略 high · f1.jpg · L3 · 角度跳变');

    click(findButton('清除全部忽略'));
    expect(document.body.textContent).toContain('清除全部忽略？');
    click(findButton('确认清除'));
    await flush(4);
    expect(api.clearIgnoredQcIssues).toHaveBeenCalledWith({ subject: '0001' });
    expect(document.body.textContent).toContain('已清除全部忽略');
    expect(document.body.textContent).not.toContain('已忽略 high · f1.jpg · L3 · 角度跳变');
    expect(document.body.textContent).toContain('暂无忽略条目');
    unmount();
  });
});

describe('Inspector template discoverability and draft reason', () => {
  it('puts the template card first and exposes text template actions', () => {
    const props = inspectorProps();
    const { unmount } = render(<Inspector {...props} />);
    const cards = Array.from(
      document.querySelectorAll<HTMLElement>('.inspector-scroll > section'),
    );
    expect(cards[0].classList.contains('template-card')).toBe(true);
    expect(cards[1].classList.contains('readout-card')).toBe(true);
    expect(cards[2].classList.contains('measurements-card')).toBe(true);

    const importButton = findButton('导入');
    const libraryButton = findButton('模板库');
    expect(importButton).not.toBeNull();
    expect(libraryButton).not.toBeNull();
    expect(importButton?.disabled).toBe(false);
    expect(libraryButton?.disabled).toBe(false);
    click(importButton);
    click(libraryButton);
    expect(props.onImportTemplate).toHaveBeenCalledTimes(1);
    expect(props.onOpenTemplateLibrary).toHaveBeenCalledTimes(1);

    const draftButton = findButton('保存草稿');
    expect(draftButton?.disabled).toBe(true);
    expect(draftButton?.getAttribute('title')).toBe('保存草稿（不确认）');
    unmount();
  });

  it('keeps template actions disabled in blind mode and shows save draft reason', () => {
    const props = {
      ...inspectorProps(),
      repeatId: 'R1',
      saveDraftDisabledReason:
        '该椎体已有已确认记录，不能保存为草稿；请使用“确认”覆盖并确认，或先取消编辑。',
    };
    const { unmount } = render(<Inspector {...props} />);
    const importButton = findButton('导入');
    const libraryButton = findButton('模板库');
    expect(importButton?.disabled).toBe(true);
    expect(libraryButton?.disabled).toBe(true);
    expect(importButton?.getAttribute('title')).toContain('盲标模式下不可修改共享模板');
    expect(libraryButton?.getAttribute('title')).toContain('盲标模式下不可修改共享模板');
    const draftButton = findButton('保存草稿');
    expect(draftButton?.disabled).toBe(true);
    expect(draftButton?.getAttribute('title')).toBe(props.saveDraftDisabledReason);
    unmount();
  });
});

describe('Toolbar draft reason and key button labels', () => {
  it('uses the disabled reason for save draft and marks key buttons', () => {
    const reason =
      '该椎体已有已确认记录，不能保存为草稿；请使用“确认”覆盖并确认，或先取消编辑。';
    const props = { ...toolbarProps(), saveDraftDisabledReason: reason };
    const { unmount } = render(<Toolbar {...props} />);
    const draftButton = findButton('保存草稿');
    expect(draftButton?.disabled).toBe(true);
    expect(draftButton?.getAttribute('title')).toBe(reason);
    expect(document.querySelector('.toolbar-place-btn')).not.toBeNull();
    expect(document.querySelector('.toolbar-fit-btn')).not.toBeNull();
    expect(document.querySelector('.toolbar-place-btn .btn-label')?.textContent).toBe(
      '放置模板',
    );
    expect(document.querySelector('.toolbar-fit-btn .btn-label')?.textContent).toBe('适合');
    unmount();
  });
});
