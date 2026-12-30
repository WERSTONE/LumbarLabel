import { describe, expect, it, vi } from 'vitest';
import { filterCommands } from '../lib/commandPalette';
import { buildCommandActions, type CommandPaletteHandlers } from '../lib/commandActions';
import type { AppState } from '../hooks/useAppState';

function baseState(overrides: Partial<Record<string, unknown>> = {}) {
  const state = {
    phase: 'ready',
    subject: '0001',
    series: '高剂量X线',
    frame: 'R01.jpg',
    frames: [
      { name: 'R01.jpg', stem: 'R01', status: 'confirmed' },
      { name: 'R02.jpg', stem: 'R02', status: 'none' },
      { name: 'R03.jpg', stem: 'R03', status: 'draft', ai_drafts: 1 },
    ],
    subjects: [
      { name: '0001', total_images: 3 },
      { name: '0002', total_images: 5 },
    ],
    seriesList: [
      { name: '高剂量X线', count: 3 },
      { name: '低剂量X线序列', count: 300 },
    ],
    vertebra: 'L3',
    invert: false,
    overlay: true,
    crosshair: false,
    onionSkin: false,
    activeRepeat: null,
    reloadFrame: vi.fn(),
    toggleInvert: vi.fn(),
    toggleOverlay: vi.fn(),
    toggleCrosshair: vi.fn(),
    toggleOnionSkin: vi.fn(),
    selectVertebra: vi.fn(),
    selectFrame: vi.fn(),
    ...overrides,
  };
  return state as unknown as AppState;
}

function handlers(): CommandPaletteHandlers {
  return {
    selectSubject: vi.fn(),
    selectSeries: vi.fn(),
    openReviewQueue: vi.fn(),
    openQc: vi.fn(),
    openExport: vi.fn(),
    openRepeats: vi.fn(),
    openBackup: vi.fn(),
    openTemplateImport: vi.fn(),
    openTemplateLibrary: vi.fn(),
    openCurves: vi.fn(),
    openHistory: vi.fn(),
    openMcpConfig: vi.fn(),
    openSettings: vi.fn(),
    openShortcuts: vi.fn(),
  };
}

describe('buildCommandActions', () => {
  it('builds static, object/series, vertebra and searchable frame commands', () => {
    const state = baseState();
    const actions = buildCommandActions(state, handlers());
    const byLabel = (label: string) => actions.find((action) => action.label === label);

    expect(byLabel('打开设置')).toBeTruthy();
    expect(byLabel('切换到对象 0002')?.hint).toBe('5 帧');
    expect(byLabel('切换到序列 低剂量X线序列')).toBeTruthy();
    expect(byLabel('选择椎体 S1')).toBeTruthy();
    expect(byLabel('切换到对象 0001')).toBeUndefined();
    expect(byLabel('切换到序列 高剂量X线')).toBeUndefined();

    const frameAction = byLabel('002 · R02');
    expect(frameAction).toBeTruthy();
    frameAction!.run();
    expect(state.selectFrame).toHaveBeenCalledWith('R02.jpg');

    expect(filterCommands(actions, '002').map((a) => a.id)).toContain('frame-R02.jpg');
    expect(filterCommands(actions, 'AI 草稿')[0]?.id).toBe('frame-R03.jpg');
  });

  it('invokes navigation/dialog handlers and hides export/template actions in blind mode', () => {
    const state = baseState();
    const h = handlers();
    const actions = buildCommandActions(state, h);
    actions.find((a) => a.id === 'subject-0002')!.run();
    expect(h.selectSubject).toHaveBeenCalledWith('0002');
    actions.find((a) => a.id === 'series-低剂量X线序列')!.run();
    expect(h.selectSeries).toHaveBeenCalledWith('低剂量X线序列');
    actions.find((a) => a.id === 'action-export')!.run();
    expect(h.openExport).toHaveBeenCalled();
    const importAction = actions.find((a) => a.id === 'action-template-import')!;
    expect(importAction.keywords).toContain('模板库');
    expect(importAction.keywords).toContain('共享库');
    importAction.run();
    expect(h.openTemplateImport).toHaveBeenCalled();
    const libraryAction = actions.find((a) => a.id === 'action-template-library')!;
    expect(libraryAction.label).toBe('打开共享模板库');
    expect(libraryAction.keywords).toContain('共享库');
    libraryAction.run();
    expect(h.openTemplateLibrary).toHaveBeenCalled();

    const blindActions = buildCommandActions(
      baseState({ activeRepeat: 'R2' }),
      h,
    );
    expect(blindActions.some((a) => a.id === 'action-export')).toBe(false);
    expect(blindActions.some((a) => a.id === 'action-template-import')).toBe(false);
    expect(blindActions.some((a) => a.id === 'action-template-library')).toBe(false);
    expect(
      buildCommandActions(baseState({ subject: null }), h).some(
        (a) => a.id === 'action-template-library',
      ),
    ).toBe(false);
  });
});
