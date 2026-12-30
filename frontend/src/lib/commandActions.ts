import { VERTEBRAE } from '../api/types';
import type { CommandAction } from '../components/CommandPalette';
import type { AppState } from '../hooks/useAppState';
import { FRAME_STATUS_LABELS } from '../state';

export interface CommandPaletteHandlers {
  selectSubject: (name: string) => void;
  selectSeries: (name: string) => void;
  openReviewQueue: () => void;
  openQc: () => void;
  openExport: () => void;
  openRepeats: () => void;
  openBackup: () => void;
  openTemplateImport: () => void;
  openTemplateLibrary: () => void;
  openCurves: () => void;
  openHistory: () => void;
  openMcpConfig: () => void;
  openSettings: () => void;
  openShortcuts: () => void;
}

/**
 * Builds the Ctrl/Cmd+K command palette actions from the current workspace
 * state. Kept as a pure helper so App.tsx only wires callbacks.
 */
export function buildCommandActions(
  state: AppState,
  handlers: CommandPaletteHandlers,
): CommandAction[] {
  const actions: CommandAction[] = [];

  if (state.subject) {
    actions.push(
      {
        id: 'action-reload-frame',
        group: '当前帧',
        label: '重新载入当前帧',
        hint: 'F5',
        keywords: '刷新 重新加载 reload 当前帧',
        run: () => void state.reloadFrame(),
      },
      ...(state.activeRepeat
        ? []
        : [
            {
              id: 'action-export',
              group: '当前帧',
              label: '导出结果…',
              hint: 'CSV / LabelMe / 分支 / 质控报告',
              keywords: '导出 下载 export 报告',
              run: handlers.openExport,
            },
          ]),
      {
        id: 'action-qc',
        group: '复核与质控',
        label: '打开可疑帧检查',
        hint: 'QC',
        keywords: '质控 可疑帧 检查 qc',
        run: handlers.openQc,
      },
      {
        id: 'action-review-queue',
        group: '复核与质控',
        label: '打开待复核队列',
        keywords: '复核 队列 草稿 review queue',
        run: handlers.openReviewQueue,
      },
      {
        id: 'action-backup',
        group: '复核与质控',
        label: '打开备份与恢复',
        keywords: '备份 恢复 损坏 backup restore',
        run: handlers.openBackup,
      },
      {
        id: 'action-curves',
        group: '复核与质控',
        label: '打开角度曲线仪表盘',
        keywords: '曲线 角度 lambda 图表 chart 异常',
        run: handlers.openCurves,
      },
      {
        id: 'action-history',
        group: '复核与质控',
        label: '打开操作历史',
        keywords: '历史 撤销 重做 history undo redo',
        run: handlers.openHistory,
      },
      {
        id: 'action-repeats',
        group: '复核与质控',
        label: '打开盲标与重复性',
        keywords: '盲标 重复性 副本 blind repeat',
        run: handlers.openRepeats,
      },
    );
    if (!state.activeRepeat) {
      actions.push(
        {
          id: 'action-template-import',
          group: '当前帧',
          label: '从其他对象导入模板…',
          keywords: '模板 模板库 共享库 导入 template import',
          run: handlers.openTemplateImport,
        },
        {
          id: 'action-template-library',
          group: '当前帧',
          label: '打开共享模板库',
          keywords: '模板 模板库 共享库 template library',
          run: handlers.openTemplateLibrary,
        },
      );
    }
  }

  actions.push(
    {
      id: 'toggle-invert',
      group: '显示',
      label: '切换反色显示',
      hint: state.invert ? '当前：开启' : '当前：关闭',
      keywords: '反色 invert 显示',
      run: state.toggleInvert,
    },
    {
      id: 'toggle-overlay',
      group: '显示',
      label: state.overlay ? '隐藏已有标注' : '显示已有标注',
      hint: state.overlay ? '当前：开启' : '当前：关闭',
      keywords: '标注 显示 隐藏 overlay',
      run: state.toggleOverlay,
    },
    {
      id: 'toggle-crosshair',
      group: '显示',
      label: '切换十字参考线',
      hint: state.crosshair ? '当前：开启' : '当前：关闭',
      keywords: '十字 参考线 准星 crosshair',
      run: state.toggleCrosshair,
    },
    {
      id: 'toggle-onion',
      group: '显示',
      label: '切换上一帧轮廓',
      hint: state.onionSkin ? '当前：开启' : '当前：关闭',
      keywords: '上一帧 轮廓 洋葱 onion',
      run: state.toggleOnionSkin,
    },
    {
      id: 'open-settings',
      group: '界面',
      label: '打开设置',
      hint: 'Ctrl+,',
      keywords: '设置 配置 模型 数据目录 备份 settings',
      run: handlers.openSettings,
    },
    {
      id: 'open-shortcuts',
      group: '界面',
      label: '查看快捷键帮助',
      hint: 'F1',
      keywords: '快捷键 帮助 help shortcuts',
      run: handlers.openShortcuts,
    },
    {
      id: 'open-mcp-config',
      group: '界面',
      label: '打开 MCP 配置向导',
      keywords: 'mcp 配置 向导 claude cursor vscode config',
      run: handlers.openMcpConfig,
    },
  );

  if (!state.subject) return actions;

  for (const level of VERTEBRAE) {
    actions.push({
      id: `vertebra-${level}`,
      group: '标注',
      label: `选择椎体 ${level}`,
      hint: level === state.vertebra ? '当前活动椎体' : undefined,
      keywords: `${level} 椎体 vertebra`,
      run: () => state.selectVertebra(level),
    });
  }

  for (const subject of state.subjects) {
    if (subject.name === state.subject) continue;
    actions.push({
      id: `subject-${subject.name}`,
      group: '对象与序列',
      label: `切换到对象 ${subject.name}`,
      hint: `${subject.total_images} 帧`,
      keywords: `对象 subject ${subject.name}`,
      run: () => handlers.selectSubject(subject.name),
    });
  }

  for (const series of state.seriesList) {
    if (series.name === state.series) continue;
    actions.push({
      id: `series-${series.name}`,
      group: '对象与序列',
      label: `切换到序列 ${series.name}`,
      hint: `${series.count} 帧`,
      keywords: `序列 series ${series.name}`,
      run: () => handlers.selectSeries(series.name),
    });
  }

  state.frames.forEach((frame, index) => {
    const number = String(index + 1).padStart(3, '0');
    const statusLabel = FRAME_STATUS_LABELS[frame.status] ?? frame.status;
    const aiHint = (frame.ai_drafts ?? 0) > 0 ? ` · ${frame.ai_drafts} 条 AI 草稿` : '';
    actions.push({
      id: `frame-${frame.name}`,
      group: '跳转到帧',
      label: `${number} · ${frame.stem || frame.name}`,
      hint: `${statusLabel}${aiHint}`,
      keywords: `${number} ${frame.name} ${frame.stem} 帧 frame ${statusLabel}`,
      run: () => state.selectFrame(frame.name),
    });
  });

  return actions;
}
