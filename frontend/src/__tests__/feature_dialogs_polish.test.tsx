import { act } from 'react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import type {
  BranchRecord,
  CurveFramePoint,
  CurveMeasurementPoint,
  CurvesResponse,
  FrameInfo,
  RepeatAggregateResponse,
  RepeatCompareResponse,
} from '../api/types';
import { BranchesDialog } from '../components/BranchesDialog';
import { CurveDashboardDialog } from '../components/CurveDashboardDialog';
import {
  RepeatAggregateDialog,
  RepeatCompareDialog,
} from '../components/RepeatDialogs';
import {
  click,
  findButton,
  flush,
  render,
} from './test_utils';

const api = vi.hoisted(() => ({
  fetchCurves: vi.fn(),
}));

vi.mock('../api/client', () => ({
  fetchCurves: api.fetchCurves,
  safeErrorMessage: (error: unknown) =>
    error instanceof Error ? error.message : String(error),
}));

function measure(angle: number): CurveMeasurementPoint {
  return {
    angle_deg: angle,
    lam: 0.9,
    centroid: [100, 120],
    area_px2: 4200,
    review_state: 'confirmed',
  };
}

const curveFrames: CurveFramePoint[] = [
  {
    index: 1,
    frame: 'f001.jpg',
    stem: 'f001',
    status: 'confirmed',
    recorded: 1,
    missing: [],
    measurements: { L1: measure(12) },
  },
  {
    index: 2,
    frame: 'f002.jpg',
    stem: 'f002',
    status: 'confirmed',
    recorded: 1,
    missing: [],
    measurements: { L1: measure(14) },
  },
];

const curvesResponse: CurvesResponse = {
  subject: '0001',
  series: 'sagittal',
  repeat: null,
  vertebrae: ['L1'],
  frames: curveFrames,
  issues: [],
  thresholds: {
    angle_threshold: 10,
    shift_ratio: 0.2,
    lam_ratio: 0.15,
    edge_threshold: 0.5,
  },
};

const frameInfo = (stem: string): FrameInfo => ({
  name: `${stem}.jpg`,
  stem,
  status: 'confirmed',
});

beforeEach(() => {
  vi.clearAllMocks();
});

afterEach(() => {
  document.body.innerHTML = '';
});

describe('CurveDashboardDialog hover reference polish', () => {
  it('shows a reference guide and ring on focus and clears them on blur and metric change', async () => {
    api.fetchCurves.mockResolvedValue(curvesResponse);
    const { unmount } = render(
      <CurveDashboardDialog
        subject="0001"
        series="sagittal"
        seriesList={[{ name: 'sagittal', count: 2 }]}
        onClose={vi.fn()}
        onJump={vi.fn()}
      />,
    );
    await flush();

    expect(document.querySelector('.curve-hover-guide')).toBeNull();
    expect(document.querySelector('.curve-hover-ring')).toBeNull();

    const group = document.querySelector<SVGGElement>('.curve-point-group');
    expect(group).not.toBeNull();
    act(() => {
      group!.focus();
    });
    expect(document.querySelector('.curve-hover-guide')).not.toBeNull();
    expect(document.querySelector('.curve-hover-ring')).not.toBeNull();
    expect(document.querySelector('.curve-hover-info')?.textContent).toContain(
      'f001.jpg · L1 · 12.0°',
    );

    act(() => {
      group!.blur();
    });
    expect(document.querySelector('.curve-hover-guide')).toBeNull();
    expect(document.querySelector('.curve-hover-ring')).toBeNull();

    act(() => {
      group!.focus();
    });
    expect(document.querySelector('.curve-hover-guide')).not.toBeNull();
    click(findButton('λ'));
    expect(document.querySelector('.curve-hover-guide')).toBeNull();
    expect(document.querySelector('.curve-hover-ring')).toBeNull();
    unmount();
  });
});

describe('BranchesDialog confirmation and edit flow', () => {
  const branches: BranchRecord[] = [
    { action: 'flexion', phase: 'outbound', start: 'f001', end: 'f002' },
  ];

  function renderDialog(onDelete = vi.fn(async () => null)) {
    const onRefresh = vi.fn(async () => branches);
    const rendered = render(
      <BranchesDialog
        subject="0001"
        series="high"
        branches={branches}
        frames={[frameInfo('f001'), frameInfo('f002')]}
        currentFrame="f001.jpg"
        onClose={vi.fn()}
        onRefresh={onRefresh}
        onSave={vi.fn(async () => null)}
        onDelete={onDelete}
        onJump={vi.fn()}
      />,
    );
    return { ...rendered, onDelete, onRefresh };
  }

  it('requires inline confirmation before deleting and exits edit mode cleanly', async () => {
    const { unmount, onDelete } = renderDialog();
    await flush();

    click(findButton('编辑'));
    expect(findButton('保存修改')).not.toBeNull();
    click(findButton('取消编辑'));
    expect(findButton('新建分支')).not.toBeNull();

    click(findButton('删除'));
    expect(document.body.textContent).toContain('删除？');
    expect(onDelete).not.toHaveBeenCalled();

    click(findButton('确认'));
    await flush();
    expect(onDelete).toHaveBeenCalledWith(0);
    unmount();
  });
});

describe('Repeat comparison and aggregate dialogs', () => {
  const compareR1: RepeatCompareResponse = {
    rows: [{ vertebra: 'L1', status: 'both', distance_px: 1.2 }],
    summary: { n: 1, missing_in_repeat: 0, missing_in_primary: 0, sign_mismatch: 0 },
  };
  const compareR2: RepeatCompareResponse = {
    rows: [],
    summary: { n: 0, missing_in_repeat: 0, missing_in_primary: 0, sign_mismatch: 0 },
  };

  it('reloads when switching the comparison repeat and shows a compact empty state', async () => {
    const onLoad = vi.fn(async (repeatId: string) =>
      repeatId === 'R1' ? compareR1 : compareR2,
    );
    const { unmount } = render(
      <RepeatCompareDialog
        frameLabel="0001 · high · f001.jpg"
        repeatIds={['R1', 'R2']}
        initialRepeat="R1"
        onClose={vi.fn()}
        onLoad={onLoad}
      />,
    );
    await flush();
    expect(onLoad).toHaveBeenCalledWith('R1');
    expect(document.querySelector('.repeat-compare-table')).not.toBeNull();
    const summary = document.querySelector<HTMLElement>('.summary-grid');
    expect(summary?.getAttribute('role')).toBe('group');
    expect(summary?.getAttribute('aria-label')).toContain('双方均测');

    click(
      document.querySelector<HTMLButtonElement>(
        'button[aria-label="选择对比盲标副本"]',
      ),
    );
    const option = Array.from(
      document.querySelectorAll<HTMLElement>('[role="option"]'),
    ).find((element) => element.textContent?.trim() === 'R2');
    click(option ?? null);
    await flush();
    expect(onLoad).toHaveBeenLastCalledWith('R2');
    expect(document.body.textContent).toContain('双方均无测量');
    expect(document.querySelector('.repeat-compare-table')).toBeNull();
    unmount();
  });

  it('shows an explicit empty state when aggregate has no vertebra rows', async () => {
    const aggregate: RepeatAggregateResponse = {
      summary: { frames: 0, repeats: 0, pairs: 0 },
      by_vertebra: {},
    };
    const { unmount } = render(
      <RepeatAggregateDialog
        subject="0001"
        onClose={vi.fn()}
        onLoad={vi.fn(async () => aggregate)}
      />,
    );
    await flush();
    expect(document.body.textContent).toContain('暂无椎体统计');
    expect(document.querySelector('.repeat-aggregate-table')).toBeNull();
    expect(
      document.querySelector('.summary-grid')?.getAttribute('aria-label'),
    ).toContain('双方均测');
    unmount();
  });
});
