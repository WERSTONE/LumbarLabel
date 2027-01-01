import {
  VERTEBRAE,
  type ContextResponse,
  type Vertebra,
} from '../../api/types';
import { isLlmSource } from '../../lib/agentProcess';

export type TargetTone =
  | 'ai'
  | 'manual'
  | 'confirmed'
  | 'missing'
  | 'empty'
  | 'unknown'
  | 'repeat';

export interface TargetVertebraInfo {
  level: Vertebra;
  statusLabel: string;
  tone: TargetTone;
  hasTemplate: boolean | null;
  templateLabel: string;
  blockedReason: string | null;
  note: string;
  tooltip: string;
}

export function buildTargetVertebraInfo(
  level: Vertebra,
  context: ContextResponse | null,
  repeat: string | null,
): TargetVertebraInfo {
  const hasTemplate = context
    ? (context.templates?.[level]?.length ?? 0) > 0
    : null;
  const templateLabel =
    hasTemplate === true ? '有模板' : hasTemplate === false ? '无模板' : '模板未知';
  const templateBlock = hasTemplate === false ? '无模板，无法定位/拟合' : null;

  if (repeat) {
    const blockedReason = templateBlock;
    const note = blockedReason
      ? `${blockedReason}，请改选其他椎体`
      : '仅作用于当前盲标副本，不读取主标注状态';
    return {
      level,
      statusLabel: '盲标副本',
      tone: 'repeat',
      hasTemplate,
      templateLabel,
      blockedReason,
      note,
      tooltip: [level, '盲标副本', templateLabel, blockedReason ?? note].join(' · '),
    };
  }

  if (!context) {
    return {
      level,
      statusLabel: '未知',
      tone: 'unknown',
      hasTemplate,
      templateLabel,
      blockedReason: null,
      note: '当前帧状态未知（上下文未载入），仍可运行',
      tooltip: [level, '未知', templateLabel, '上下文未载入'].join(' · '),
    };
  }

  const detail = context.frame_detail;
  const measurement = detail?.vertebrae?.[level];
  const missing = detail?.missing?.[level];
  let statusLabel = '未标注';
  let tone: TargetTone = 'empty';
  let blockedReason: string | null = null;

  if (measurement) {
    const isDraft = measurement.review_state === 'draft';
    if (!isDraft) {
      statusLabel = '已确认';
      tone = 'confirmed';
      blockedReason = '已确认记录不会被 AI 覆盖';
    } else if (isLlmSource(measurement.source)) {
      statusLabel = 'AI 草稿';
      tone = 'ai';
    } else {
      statusLabel = '人工草稿';
      tone = 'manual';
      blockedReason = '人工草稿不会被 AI 覆盖';
    }
  } else if (missing) {
    const isDraft = missing.review_state === 'draft';
    if (!isDraft) {
      statusLabel = '缺失 · 已确认';
      tone = 'confirmed';
      blockedReason = '已确认缺失记录不会被 AI 覆盖';
    } else if (isLlmSource(missing.source)) {
      statusLabel = '缺失 · AI 草稿';
      tone = 'missing';
    } else {
      statusLabel = '缺失 · 人工草稿';
      tone = 'manual';
      blockedReason = '人工缺失草稿不会被 AI 覆盖';
    }
  }

  if (templateBlock) {
    blockedReason = blockedReason
      ? `${blockedReason}；${templateBlock}`
      : templateBlock;
    if (tone === 'empty') tone = 'unknown';
  }

  const note = blockedReason
    ? `${blockedReason}，请改选其他椎体`
    : tone === 'ai'
      ? 'AI 可替换自己生成的草稿'
      : 'AI 仅生成草稿，不会自动确认';
  return {
    level,
    statusLabel,
    tone,
    hasTemplate,
    templateLabel,
    blockedReason,
    note,
    tooltip: [
      level,
      statusLabel,
      templateLabel,
      blockedReason ?? note,
    ].join(' · '),
  };
}

export function buildTargetInfoByLevel(
  context: ContextResponse | null,
  repeat: string | null,
): Record<Vertebra, TargetVertebraInfo> {
  const rawTargetInfoByLevel = Object.fromEntries(
    VERTEBRAE.map((level) => [
      level,
      buildTargetVertebraInfo(level, context, repeat),
    ]),
  ) as Record<Vertebra, TargetVertebraInfo>;
  const allTargetsBlocked = VERTEBRAE.every(
    (level) => Boolean(rawTargetInfoByLevel[level].blockedReason),
  );
  return Object.fromEntries(
    VERTEBRAE.map((level) => {
      const info = rawTargetInfoByLevel[level];
      if (allTargetsBlocked && info.blockedReason) {
        return [
          level,
          {
            ...info,
            note: '本帧全部椎体已有记录或不可用，无可标注目标',
          },
        ];
      }
      return [level, info];
    }),
  ) as Record<Vertebra, TargetVertebraInfo>;
}

export function TargetPicker({
  targetVertebra,
  targetEdited,
  targetInfoByLevel,
  selectedTargetInfo,
  running,
  starting,
  onSelect,
}: {
  targetVertebra: Vertebra;
  targetEdited: boolean;
  targetInfoByLevel: Record<Vertebra, TargetVertebraInfo>;
  selectedTargetInfo: TargetVertebraInfo;
  running: boolean;
  starting: boolean;
  onSelect: (level: Vertebra) => void;
}) {
  return (
          <div className="agent-target">
            <div className="agent-target-head">
              <span className="field-label">目标椎体</span>
              <span
                className="agent-target-follow"
                title={
                  targetEdited
                    ? '已手动选择目标椎体；开始任务将使用所选目标'
                    : '当前跟随工具栏活动椎体；点击任意椎体可固定目标'
                }
              >
                {targetEdited ? '手动选择' : '跟随工具栏'}
              </span>
            </div>
            <div className="agent-target-grid" role="group" aria-label="目标椎体">
              {VERTEBRAE.map((level) => {
                const info = targetInfoByLevel[level];
                const active = level === targetVertebra;
                const blocked = Boolean(info.blockedReason);
                return (
                  <button
                    key={level}
                    type="button"
                    className={`agent-target-btn${active ? ' is-active' : ''}${
                      blocked ? ' is-blocked' : ''
                    }`}
                    aria-label={`目标椎体 ${level}：${info.statusLabel}，${info.templateLabel}${
                      info.blockedReason ? `，${info.blockedReason}` : ''
                    }`}
                    aria-disabled={blocked || undefined}
                    aria-pressed={active}
                    title={info.tooltip}
                    disabled={running || starting}
                    onClick={() => onSelect(level)}
                  >
                    <span>{level}</span>
                    <span
                      className={`agent-target-dot is-${info.tone}`}
                      aria-hidden="true"
                    />
                  </button>
                );
              })}
            </div>
            <div
              id="agent-target-status-card"
              className={`agent-target-status is-${selectedTargetInfo.tone}${
                selectedTargetInfo.blockedReason ? ' is-blocked' : ''
              }`}
              role="status"
            >
              <div className="agent-target-status-line">
                <span
                  className={`agent-target-dot is-${selectedTargetInfo.tone}`}
                  aria-hidden="true"
                />
                <span className="agent-target-selected">{targetVertebra}</span>
                <span className="agent-target-state">
                  {selectedTargetInfo.statusLabel}
                </span>
                <span
                  className={`agent-target-template${
                    selectedTargetInfo.hasTemplate === false ? ' is-missing' : ''
                  }`}
                >
                  {selectedTargetInfo.templateLabel}
                </span>
              </div>
              <span className="agent-target-note" title={selectedTargetInfo.note}>
                {selectedTargetInfo.note}
              </span>
            </div>
          </div>
  );
}
