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
import { QcDialog } from '../components/QcDialog';
import { Titlebar } from '../components/Titlebar';
import {
  buildCurveSeries,
  computeYDomain,
  mapIssuesByPoint,
  pointKey,
} from '../lib/curves';
import {
  formatHistoryTime,
  historyStateLabel,
  historyTargetPosition,
  isCurrentHistoryEntry,
} from '../lib/history';
import {
  click,
  findButton,
  findButtonContaining,
  flush,
  render,
  setInputValue,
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

const fullMeasurements: Record<string, CurveMeasurementPoint> = {
  L1: measure(12, 0.9),
  L2: measure(14, 0.92),
  L3: measure(16, 0.95),
  L4: measure(18, 0.97),
  L5: measure(20, 1.01),
  S1: measure(22, 1.05),
};

const curveFrames: CurveFramePoint[] = [
  {
    index: 1,
    frame: 'f001.jpg',
    stem: 'f001',
    status: 'confirmed',
    recorded: 6,
    missing: [],
    measurements: fullMeasurements,
  },
  {
    index: 2,
    frame: 'f002.jpg',
    stem: 'f002',
    status: 'draft',
    recorded: 2,
    missing: ['L3', 'L4', 'L5', 'S1'],
    measurements: {
      L1: measure(13.5, 0.91, 'draft'),
      L2: measure(15.2, 0.93, 'draft'),
    },
  },
  {
    index: 3,
    frame: 'f003.jpg',
    stem: 'f003',
    status: 'confirmed',
    recorded: 6,
    missing: [],
    measurements: {
      L1: measure(11, 0.89),
      L2: measure(13, 0.9),
      L3: measure(17, 0.96),
      L4: measure(19, 0.99),
      L5: measure(21, 1.02),
      S1: measure(23, 1.06),
    },
  },
];

const curvesResponse: CurvesResponse = {
  subject: '0001',
  series: 'sagittal',
  repeat: null,
  vertebrae: ['L1', 'L2', 'L3', 'L4', 'L5', 'S1'],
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
  redo_count: 1,
  position: 2,
  entries: [
    {
      index: 0,
      label: '保存 L2',
      created_at: '2025-01-02T03:04:05Z',
      state: 'applied',
    },
    {
      index: 1,
      label: '保存 L3',
      created_at: '2025-01-02T03:05:05Z',
      state: 'applied',
    },
    {
      index: 2,
      label: '删除 L4',
      created_at: '',
      state: 'undone',
    },
  ],
};

function deferred<T>() {
  let resolve: (value: T) => void = () => undefined;
  let reject: (reason?: unknown) => void = () => undefined;
  const promise = new Promise<T>((res, rej) => {
    resolve = res;
    reject = rej;
  });
  return { promise, resolve, reject };
}

beforeEach(() => {
  vi.resetAllMocks();
  document.body.innerHTML = '';
});

afterEach(() => {
  document.body.innerHTML = '';
});

describe('curve helpers', () => {
  it('breaks segments on missing measurements and computes domain/markers', () => {
    const frames: CurveFramePoint[] = [
      {
        index: 1,
        frame: 'a.jpg',
        stem: 'a',
        status: 'confirmed',
        recorded: 1,
        missing: [],
        measurements: { L1: measure(10, 0.9) },
      },
      {
        index: 2,
        frame: 'b.jpg',
        stem: 'b',
        status: 'none',
        recorded: 0,
        missing: ['L1'],
        measurements: {},
      },
      {
        index: 3,
        frame: 'c.jpg',
        stem: 'c',
        status: 'confirmed',
        recorded: 1,
        missing: [],
        measurements: { L1: measure(20, 1.4, 'draft') },
      },
    ];
    const curves = buildCurveSeries(frames, ['L1'], 'angle');
    expect(curves).toHaveLength(1);
    expect(curves[0].points).toHaveLength(2);
    expect(curves[0].segments).toHaveLength(2);
    expect(curves[0].points[1].reviewState).toBe('draft');

    const angleDomain = computeYDomain(curves, 'angle');
    expect(angleDomain.min).toBeLessThanOrEqual(0);
    expect(angleDomain.max).toBeGreaterThanOrEqual(20);
    expect(angleDomain.ticks.length).toBeGreaterThanOrEqual(3);

    const lamDomain = computeYDomain(
      buildCurveSeries(frames, ['L1'], 'lam'),
      'lam',
    );
    expect(lamDomain.min).toBeLessThan(0.9);
    expect(lamDomain.max).toBeGreaterThan(1.4);

    const issues = [
      { ...qcIssue, series: 'sagittal', frame: 'b', vertebra: 'L1' },
    ];
    const mapped = mapIssuesByPoint(frames, issues);
    expect(mapped.get(pointKey(1, 'L1'))).toHaveLength(1);
  });
});

describe('history helpers', () => {
  it('formats times, labels and positions safely', () => {
    expect(formatHistoryTime('')).toBe('—');
    expect(formatHistoryTime('not-a-date')).toBe('not-a-date');
    expect(formatHistoryTime('2025-01-02T03:04:05Z')).not.toBe('—');
    expect(historyStateLabel('applied')).toBe('已应用');
    expect(historyStateLabel('undone')).toBe('已撤销');
    expect(historyTargetPosition({ index: 2 })).toBe(3);
    expect(isCurrentHistoryEntry({ index: 1 }, 2)).toBe(true);
    expect(isCurrentHistoryEntry({ index: 0 }, 2)).toBe(false);
  });
});

describe('CurveDashboardDialog', () => {
  it('loads curves, renders chart, switches metric, and jumps from points and QC list', async () => {
    api.fetchCurves.mockResolvedValue(curvesResponse);
    const onClose = vi.fn();
    const onJump = vi.fn();
    const { unmount } = render(
      <CurveDashboardDialog
        subject="0001"
        series="sagittal"
        seriesList={[
          { name: 'sagittal', count: 3 },
          { name: 'axial', count: 2 },
        ]}
        onClose={onClose}
        onJump={onJump}
      />,
    );
    expect(document.body.textContent).toContain('正在载入角度曲线');
    expect(document.body.textContent).toContain('角度曲线 · 0001');
    await flush();
    expect(api.fetchCurves).toHaveBeenCalledWith({
      subject: '0001',
      series: 'sagittal',
      repeat: undefined,
    });
    expect(document.querySelector('.curve-chart')).not.toBeNull();
    expect(document.querySelectorAll('.curve-line').length).toBeGreaterThan(0);
    expect(document.querySelectorAll('.curve-point').length).toBe(14);
    expect(document.querySelectorAll('.curve-qc-marker')).toHaveLength(1);
    expect(document.body.textContent).toContain('边缘贴合低');
    expect(document.body.textContent).toContain('角度阈值 ±10°');

    const firstPointTitle = document.querySelector('.curve-point title');
    expect(firstPointTitle?.textContent).toContain('12.0°');
    click(findButton('λ'));
    const lambdaTitle = document.querySelector('.curve-point title');
    expect(lambdaTitle?.textContent).toContain('λ 0.900');

    click(findButtonContaining('边缘贴合低'));
    expect(onJump).toHaveBeenCalledWith('sagittal', 'f002.jpg', 'L1');
    expect(onClose).toHaveBeenCalledTimes(1);

    onClose.mockClear();
    onJump.mockClear();
    const point = document.querySelector('.curve-point');
    click(point);
    expect(onJump).toHaveBeenCalledWith('sagittal', 'f001.jpg', 'L1');
    expect(onClose).toHaveBeenCalledTimes(1);
    unmount();
  });

  it('switches series via dropdown and reloads curves', async () => {
    api.fetchCurves.mockResolvedValue(curvesResponse);
    const { unmount } = render(
      <CurveDashboardDialog
        subject="0001"
        series="sagittal"
        seriesList={[
          { name: 'sagittal', count: 3 },
          { name: 'axial', count: 2 },
        ]}
        onClose={vi.fn()}
        onJump={vi.fn()}
      />,
    );
    await flush();
    const trigger = document.querySelector<HTMLButtonElement>(
      'button[aria-label="选择曲线序列"]',
    );
    click(trigger);
    const option = Array.from(document.querySelectorAll<HTMLElement>('[role="option"]')).find(
      (element) => element.textContent?.trim() === 'axial',
    );
    click(option ?? null);
    await flush();
    expect(api.fetchCurves).toHaveBeenLastCalledWith({
      subject: '0001',
      series: 'axial',
      repeat: undefined,
    });
    unmount();
  });

  it('shows empty state when the series has no measurements', async () => {
    api.fetchCurves.mockResolvedValue({
      ...curvesResponse,
      frames: [
        {
          ...curveFrames[0],
          measurements: {},
          recorded: 0,
        },
      ],
      issues: [],
    });
    const { unmount } = render(
      <CurveDashboardDialog
        subject="0001"
        series="sagittal"
        seriesList={[{ name: 'sagittal', count: 1 }]}
        onClose={vi.fn()}
        onJump={vi.fn()}
      />,
    );
    await flush();
    expect(document.body.textContent).toContain('该序列尚无测量标注');
    expect(document.querySelector('.curve-chart')).toBeNull();
    unmount();
  });

  it('shows an error and retries loading', async () => {
    api.fetchCurves
      .mockRejectedValueOnce(new Error('曲线加载失败'))
      .mockResolvedValueOnce(curvesResponse);
    const { unmount } = render(
      <CurveDashboardDialog
        subject="0001"
        series="sagittal"
        seriesList={[{ name: 'sagittal', count: 3 }]}
        onClose={vi.fn()}
        onJump={vi.fn()}
      />,
    );
    await flush();
    expect(document.body.textContent).toContain('曲线加载失败');
    click(findButton('重试'));
    await flush();
    expect(api.fetchCurves).toHaveBeenCalledTimes(2);
    expect(document.querySelector('.curve-chart')).not.toBeNull();
    unmount();
  });
});

describe('HistoryDialog', () => {
  it('renders timeline, restores an entry with the right position, refreshes and notifies', async () => {
    const pending = deferred<HistoryLogResponse>();
    api.fetchHistoryLog
      .mockResolvedValueOnce(historyLog)
      .mockReturnValueOnce(pending.promise);
    api.jumpHistory.mockResolvedValue({
      ok: true,
      subject: '0001',
      action: 'jump',
      history: { can_undo: true, can_redo: true },
    });
    const onJumped = vi.fn();
    const onClose = vi.fn();
    const { unmount } = render(
      <HistoryDialog subject="0001" onClose={onClose} onJumped={onJumped} />,
    );
    expect(document.body.textContent).toContain('正在读取操作历史');
    await flush();
    expect(api.fetchHistoryLog).toHaveBeenCalledWith('0001');
    expect(document.body.textContent).toContain('保存 L2');
    expect(document.body.textContent).toContain('已应用');
    expect(document.body.textContent).toContain('已撤销');
    expect(document.body.textContent).toContain('当前第 2 步 / 共 3 步');
    const currentButton = document.querySelector<HTMLButtonElement>(
      'button[aria-label="当前位置：保存 L3"]',
    );
    expect(currentButton?.disabled).toBe(true);

    click(findButton('恢复到此状态：保存 L2'));
    expect(api.jumpHistory).toHaveBeenCalledWith('0001', 1);
    const otherButton = document.querySelector<HTMLButtonElement>(
      'button[aria-label="恢复到此状态：删除 L4"]',
    );
    expect(otherButton?.disabled).toBe(true);
    await flush(1);
    expect(onJumped).toHaveBeenCalledTimes(1);

    await act(async () => {
      pending.resolve({ ...historyLog, position: 1 });
      await Promise.resolve();
    });
    await flush(4);
    expect(api.fetchHistoryLog).toHaveBeenCalledTimes(2);
    expect(document.body.textContent).toContain('已恢复到：保存 L2');
    expect(onClose).not.toHaveBeenCalled();
    unmount();
  });

  it('resets to position 0 from the initial-state action', async () => {
    api.fetchHistoryLog
      .mockResolvedValueOnce(historyLog)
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
    expect(api.jumpHistory).not.toHaveBeenCalled();
    expect(document.body.textContent).toContain('将撤回 2 步');
    expect(document.body.textContent).toContain('之后仍可通过重做恢复，直到产生新操作');
    click(findButton('确认撤回'));
    await flush(4);
    expect(api.jumpHistory).toHaveBeenCalledWith('0001', 0);
    expect(document.body.textContent).toContain('已恢复到：初始状态');
    unmount();
  });

  it('shows the empty history state', async () => {
    api.fetchHistoryLog.mockResolvedValue({
      ...historyLog,
      position: 0,
      entries: [],
      can_undo: false,
      can_redo: false,
      undo_count: 0,
      redo_count: 0,
    });
    const { unmount } = render(
      <HistoryDialog subject="0001" onClose={vi.fn()} />,
    );
    await flush();
    expect(document.body.textContent).toContain('还没有可撤销的操作记录');
    unmount();
  });

  it('shows load error with retry and keeps the dialog on jump failure', async () => {
    api.fetchHistoryLog
      .mockRejectedValueOnce(new Error('历史读取失败'))
      .mockResolvedValue(historyLog);
    api.jumpHistory
      .mockRejectedValueOnce(new Error('历史跳转失败'))
      .mockResolvedValueOnce({
        ok: true,
        subject: '0001',
        action: 'jump',
        history: { can_undo: true, can_redo: true },
      });
    const onJumped = vi.fn();
    const { unmount } = render(
      <HistoryDialog subject="0001" onClose={vi.fn()} onJumped={onJumped} />,
    );
    await flush();
    expect(document.body.textContent).toContain('历史读取失败');
    click(findButton('重试'));
    await flush();
    expect(document.body.textContent).toContain('保存 L2');

    click(findButton('恢复到此状态：保存 L2'));
    await flush(4);
    expect(document.body.textContent).toContain('历史跳转失败');
    expect(document.body.textContent).toContain('保存 L2');
    expect(onJumped).not.toHaveBeenCalled();

    click(findButton('重试'));
    await flush(4);
    expect(api.jumpHistory).toHaveBeenCalledTimes(2);
    expect(onJumped).toHaveBeenCalledTimes(1);
    unmount();
  });
});

describe('QcDialog settings and ignore controls', () => {
  it('opens rule settings lazily, validates thresholds, saves and rescans', async () => {
    api.fetchQcSettings.mockResolvedValue(qcSettings);
    api.updateQcSettings.mockResolvedValue({
      ...qcSettings,
      thresholds: {
        angle_threshold: 12,
        shift_ratio: 0.25,
        lam_ratio: 0.2,
        edge_threshold: 0.6,
      },
    });
    const loadIssues = vi.fn(async () => qcResponse);
    const onOpenCurves = vi.fn();
    const { unmount } = render(
      <QcDialog
        subject="0001"
        loadIssues={loadIssues}
        onJump={vi.fn()}
        onClose={vi.fn()}
        onOpenCurves={onOpenCurves}
      />,
    );
    await flush();
    expect(api.fetchQcSettings).not.toHaveBeenCalled();
    click(findButtonContaining('角度曲线'));
    expect(onOpenCurves).toHaveBeenCalledTimes(1);

    click(findButton('规则设置'));
    expect(document.body.textContent).toContain('正在读取规则设置');
    await flush();
    expect(api.fetchQcSettings).toHaveBeenCalledWith('0001');
    const angleInput = document.querySelector<HTMLInputElement>(
      'input[name="angle_threshold"]',
    );
    expect(angleInput?.value).toBe('10');

    setInputValue(angleInput, '200');
    click(findButton('保存规则'));
    expect(document.body.textContent).toContain('角度阈值需在 1–120° 之间');
    expect(api.updateQcSettings).not.toHaveBeenCalled();

    setInputValue(angleInput, '12');
    setInputValue(document.querySelector('input[name="shift_ratio"]'), '0.25');
    setInputValue(document.querySelector('input[name="lam_ratio"]'), '0.2');
    setInputValue(document.querySelector('input[name="edge_threshold"]'), '0.6');
    click(findButton('保存规则'));
    await flush(3);
    expect(api.updateQcSettings).toHaveBeenCalledWith({
      subject: '0001',
      thresholds: {
        angle_threshold: 12,
        shift_ratio: 0.25,
        lam_ratio: 0.2,
        edge_threshold: 0.6,
      },
    });
    expect(document.body.textContent).toContain('已保存规则');
    expect(loadIssues).toHaveBeenCalledTimes(2);
    unmount();
  });

  it('shows settings load error with a retry inside the panel', async () => {
    api.fetchQcSettings
      .mockRejectedValueOnce(new Error('规则读取失败'))
      .mockResolvedValueOnce(qcSettings);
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
    expect(document.body.textContent).toContain('规则读取失败');
    click(findButton('重试'));
    await flush();
    expect(document.querySelector('input[name="angle_threshold"]')).not.toBeNull();
    unmount();
  });

  it('ignores an issue, shows inline status, refreshes and updates the ignored count', async () => {
    const pending = deferred<QCSettingsResponse>();
    api.fetchQcSettings.mockResolvedValue(qcSettings);
    api.ignoreQcIssue.mockReturnValue(pending.promise);
    const loadIssues = vi
      .fn()
      .mockResolvedValueOnce(qcResponse)
      .mockResolvedValueOnce({
        ...qcResponse,
        count: 0,
        total: 0,
        ignored_count: 1,
        issues: [],
      });
    const { unmount } = render(
      <QcDialog
        subject="0001"
        loadIssues={loadIssues}
        onJump={vi.fn()}
        onClose={vi.fn()}
      />,
    );
    await flush();
    click(findButton('忽略'));
    expect(api.ignoreQcIssue).toHaveBeenCalledWith({
      subject: '0001',
      series: 'high',
      frame: 'f1.jpg',
      vertebra: 'L3',
      kind: 'angle_jump',
    });
    const ignoreButton = findButton('忽略中…');
    expect(ignoreButton?.disabled).toBe(true);
    await act(async () => {
      pending.resolve({
        ...qcSettings,
        ignored: [
          {
            series: 'high',
            frame: 'f1.jpg',
            vertebra: 'L3',
            kind: 'angle_jump',
            note: '',
            created_at: '2025-01-02T03:04:05Z',
          },
        ],
      });
      await Promise.resolve();
    });
    await flush(4);
    expect(loadIssues).toHaveBeenCalledTimes(2);
    expect(document.body.textContent).toContain('已忽略 high · f1.jpg · L3 · 角度跳变');
    expect(document.body.textContent).toContain('已忽略 1 条');
    expect(document.body.textContent).toContain('未发现可疑帧');
    unmount();
  });

  it('keeps results and reports error when ignoring fails', async () => {
    api.ignoreQcIssue.mockRejectedValue(new Error('忽略失败'));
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
    click(findButton('忽略'));
    await flush();
    expect(document.body.textContent).toContain('忽略失败');
    expect(document.body.textContent).toContain('角度跳变');
    expect(loadIssues).toHaveBeenCalledTimes(1);
    unmount();
  });

  it('confirms clearing ignored issues and rescans', async () => {
    const settingsWithIgnored: QCSettingsResponse = {
      ...qcSettings,
      ignored: [
        {
          series: 'high',
          frame: 'f1.jpg',
          vertebra: 'L3',
          kind: 'angle_jump',
          note: '',
          created_at: '2025-01-02T03:04:05Z',
        },
      ],
    };
    api.fetchQcSettings.mockResolvedValue(settingsWithIgnored);
    api.clearIgnoredQcIssues.mockResolvedValue(qcSettings);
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
    expect(document.body.textContent).toContain('已忽略 1 条');
    click(findButton('清除全部忽略'));
    expect(document.body.textContent).toContain('清除全部忽略？');
    expect(api.clearIgnoredQcIssues).not.toHaveBeenCalled();
    click(findButton('确认清除'));
    await flush(4);
    expect(api.clearIgnoredQcIssues).toHaveBeenCalledWith({ subject: '0001' });
    expect(loadIssues).toHaveBeenCalledTimes(2);
    expect(document.body.textContent).toContain('已清除全部忽略');
    expect(document.body.textContent).toContain('已忽略 0 条');
    unmount();
  });

  it('keeps error retry, empty state and jump actions working', async () => {
    const loadIssues = vi
      .fn()
      .mockRejectedValueOnce(new Error('扫描失败'))
      .mockResolvedValueOnce({ ...qcResponse, count: 0, total: 0, issues: [] });
    const { unmount, container } = render(
      <QcDialog
        subject="0001"
        loadIssues={loadIssues}
        onJump={vi.fn()}
        onClose={vi.fn()}
      />,
    );
    await flush();
    expect(document.body.textContent).toContain('扫描失败');
    click(findButton('重试'));
    await flush();
    expect(document.body.textContent).toContain('未发现可疑帧');
    expect(container.querySelector('.qc-table')).toBeNull();
    unmount();

    const onJump = vi.fn();
    const onClose = vi.fn();
    const second = render(
      <QcDialog
        subject="0001"
        loadIssues={vi.fn(async () => qcResponse)}
        onJump={onJump}
        onClose={onClose}
      />,
    );
    await flush();
    click(findButton('跳转'));
    expect(onJump).toHaveBeenCalledWith(qcIssue);
    expect(onClose).toHaveBeenCalledTimes(1);
    second.unmount();
  });
});

describe('Titlebar analytics/history entries', () => {
  it('renders optional history and curves items in the tools menu only when handlers are provided', () => {
    const onOpenCurves = vi.fn();
    const onOpenHistory = vi.fn();
    const { unmount } = render(
      <Titlebar
        contextText="0001 · high"
        onOpenCurves={onOpenCurves}
        onOpenHistory={onOpenHistory}
      />,
    );
    const trigger = document.querySelector<HTMLButtonElement>(
      'button[aria-haspopup="menu"]',
    );
    expect(trigger).not.toBeNull();
    click(trigger);
    const findItem = (label: string) =>
      Array.from(document.querySelectorAll<HTMLButtonElement>('[role="menuitem"]')).find(
        (item) => item.textContent?.includes(label),
      ) ?? null;
    const curvesItem = findItem('角度曲线');
    const historyItem = findItem('操作历史');
    expect(curvesItem).not.toBeNull();
    expect(historyItem).not.toBeNull();
    click(curvesItem);
    expect(onOpenCurves).toHaveBeenCalledTimes(1);
    click(trigger);
    click(findItem('操作历史'));
    expect(onOpenHistory).toHaveBeenCalledTimes(1);
    unmount();

    const plain = render(<Titlebar contextText="0001 · high" />);
    expect(
      document.querySelector('button[aria-label="角度曲线仪表盘"]'),
    ).toBeNull();
    expect(document.querySelector('button[aria-label="操作历史"]')).toBeNull();
    expect(document.querySelector('button[aria-haspopup="menu"]')).toBeNull();
    plain.unmount();
  });
});
