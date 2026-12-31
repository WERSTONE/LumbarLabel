import { describe, expect, it } from 'vitest';
import type { AgentActionData, AgentToolEvent } from '../api/types';
import {
  actionableEvents,
  agentActionKind,
  agentEventRound,
  agentStepTiming,
  conciseGhostReason,
  describeAgentAction,
  foldAgentGhosts,
  formatAgentDuration,
  formatAgentMs,
  formatAgentTokens,
  formatMissingReason,
  readableAgentError,
  ghostsForFrame,
  latestActionEvent,
  shouldHideReplayMeasurement,
  transformSummary,
} from './agentProcess';

function event(
  seq: number,
  data: AgentActionData | null | undefined,
  overrides: Partial<AgentToolEvent> = {},
): AgentToolEvent {
  return {
    seq,
    kind: data ? 'tool' : 'status',
    name: typeof data?.tool === 'string' ? data.tool : 'tool',
    title: '步骤标题',
    detail: '',
    status: 'done',
    time: seq,
    ...(data === null ? {} : { data: data ?? undefined }),
    ...overrides,
  };
}

const baseCandidate = {
  vertebra: 'L3',
  cx: 300,
  cy: 552,
  lam: 0.31,
  phi_deg: 0,
  template_version: 1,
  template_source: 'tpl.jpg',
};

describe('foldAgentGhosts', () => {
  it('folds candidate, transform, fit and save steps into per-vertebra ghosts', () => {
    const events: AgentToolEvent[] = [
      event(1, {
        action: 'observe_frame',
        frame: 'f1.jpg',
        candidates: [baseCandidate],
      }),
      event(2, {
        action: 'transform',
        frame: 'f1.jpg',
        vertebra: 'L3',
        before: baseCandidate,
        transform: { ...baseCandidate, cx: 304, cy: 549, lam: 0.3, phi_deg: 3 },
        delta: { dx: 4, dy: -3, scale_factor: 0.96, rotate_deg: 3 },
      }),
      event(3, {
        action: 'fit',
        frame: 'f1.jpg',
        vertebra: 'L3',
        transform: { ...baseCandidate, cx: 310, cy: 540, lam: 0.32, phi_deg: 4 },
        fit: { score: 0.42 },
      }),
      event(4, {
        action: 'save_draft',
        frame: 'f1.jpg',
        candidates: [{ ...baseCandidate, cx: 311, cy: 541, lam: 0.33 }],
      }),
    ];
    const ghosts = foldAgentGhosts(events);
    expect(ghosts).toHaveLength(1);
    expect(ghosts[0]).toMatchObject({
      frame: 'f1.jpg',
      vertebra: 'L3',
      state: 'draft',
      transform: { cx: 311, cy: 541, lam: 0.33 },
      label: 'AI 草稿',
      seq: 4,
    });
  });

  it('tracks candidate transform before/score and protects saved drafts from observe updates', () => {
    const events: AgentToolEvent[] = [
      event(1, {
        action: 'propose',
        frame: 'f1.jpg',
        series: 'high',
        candidates: [baseCandidate],
      }),
      event(2, {
        action: 'fit',
        frame: 'f1.jpg',
        vertebra: 'L3',
        before: baseCandidate,
        transform: { ...baseCandidate, cx: 320, cy: 560, lam: 0.34, phi_deg: 5 },
        fit: { score: 0.47 },
      }),
      event(3, {
        action: 'save_draft',
        frame: 'f1.jpg',
        vertebra: 'L3',
        transform: { ...baseCandidate, cx: 320, cy: 560, lam: 0.34, phi_deg: 5 },
      }),
      event(4, {
        action: 'observe_vertebra',
        frame: 'f1.jpg',
        vertebra: 'L3',
        transform: { ...baseCandidate, cx: 200, cy: 200, lam: 0.5, phi_deg: 0 },
      }),
      event(5, {
        action: 'observe_frame',
        frame: 'f1.jpg',
        candidates: [{ ...baseCandidate, cx: 100, cy: 100, lam: 0.2, phi_deg: 0 }],
      }),
    ];
    const upTo2 = foldAgentGhosts(events, 2);
    expect(upTo2[0]).toMatchObject({
      state: 'candidate',
      score: 0.47,
      beforeTransform: { cx: 300, cy: 552, lam: 0.31, phi_deg: 0 },
      transform: { cx: 320, cy: 560, lam: 0.34, phi_deg: 5 },
      action: 'fit',
      series: 'high',
    });
    const latest = foldAgentGhosts(events);
    expect(latest).toHaveLength(1);
    expect(latest[0].state).toBe('draft');
    expect(latest[0].transform).toMatchObject({ cx: 320, cy: 560 });
  });

  it('allows propose/transform/fit to overwrite a candidate and saves to clear missing', () => {
    const events: AgentToolEvent[] = [
      event(1, {
        action: 'propose',
        frame: 'f1.jpg',
        candidates: [baseCandidate],
      }),
      event(2, {
        action: 'transform',
        frame: 'f1.jpg',
        vertebra: 'L3',
        transform: { ...baseCandidate, cx: 350, cy: 560, lam: 0.4, phi_deg: 8 },
      }),
    ];
    const transformed = foldAgentGhosts(events);
    expect(transformed[0]).toMatchObject({
      state: 'candidate',
      action: 'transform',
      transform: { cx: 350, cy: 560, lam: 0.4, phi_deg: 8 },
    });

    const withMissing = foldAgentGhosts([
      ...events,
      event(3, {
        action: 'mark_missing',
        frame: 'f1.jpg',
        vertebra: 'L3',
        reason: 'endplate_not_visible',
      }),
    ]);
    expect(withMissing[0]).toMatchObject({
      state: 'missing',
      vertebra: 'L3',
      reason: 'endplate_not_visible',
    });
    expect(withMissing[0].label).toBe('AI 缺失');

    const saved = foldAgentGhosts([
      ...events,
      event(4, {
        action: 'save_draft',
        frame: 'f1.jpg',
        vertebra: 'L3',
        transform: { ...baseCandidate, cx: 350, cy: 560, lam: 0.4, phi_deg: 8 },
      }),
    ]);
    expect(saved[0].state).toBe('draft');
  });

  it('replays up to a selected seq and filters ghosts by frame', () => {
    const events: AgentToolEvent[] = [
      event(1, {
        action: 'propose',
        frame: 'f1.jpg',
        candidates: [baseCandidate, { ...baseCandidate, vertebra: 'L4' }],
      }),
      event(2, {
        action: 'save_draft',
        frame: 'f1.jpg',
        candidates: [{ ...baseCandidate, cx: 320, cy: 560, lam: 0.34 }],
      }),
      event(3, {
        action: 'propose',
        frame: 'f2.jpg',
        candidates: [{ ...baseCandidate, vertebra: 'L1' }],
      }),
    ];
    expect(foldAgentGhosts(events, 1).every((ghost) => ghost.state === 'candidate')).toBe(true);
    expect(foldAgentGhosts(events, 1).length).toBe(2);
    const all = foldAgentGhosts(events, null);
    expect(ghostsForFrame(all, 'f1.jpg').map((ghost) => ghost.vertebra)).toEqual(['L3', 'L4']);
    expect(ghostsForFrame(all, 'f2.jpg')).toHaveLength(1);
    expect(ghostsForFrame(all, 'missing.jpg')).toEqual([]);
  });

  it('marks conflicts and preserves existing ghost geometry when available', () => {
    const events: AgentToolEvent[] = [
      event(1, {
        action: 'save_draft',
        frame: 'f1.jpg',
        vertebra: 'L3',
        transform: baseCandidate,
      }),
      event(
        2,
        {
          action: 'save_draft',
          tool: 'save_draft',
          frame: 'f1.jpg',
          vertebra: 'L3',
          status: 'error',
          conflict: 'manual_draft',
          message: 'manual draft exists',
        },
        { status: 'error' },
      ),
    ];
    const ghosts = foldAgentGhosts(events);
    expect(ghosts).toHaveLength(1);
    expect(ghosts[0]).toMatchObject({
      state: 'conflict',
      vertebra: 'L3',
      transform: { cx: 300, cy: 552, lam: 0.31, phi_deg: 0 },
      reason: 'manual draft exists',
      action: 'save_draft',
    });
    expect(ghosts[0].label).toContain('冲突');
  });

  it('keeps saved drafts while marking skipped partial-save vertices as conflicts', () => {
    const events: AgentToolEvent[] = [
      event(1, {
        action: 'save_draft',
        frame: 'f1.jpg',
        status: 'partial',
        candidates: [{ ...baseCandidate, vertebra: 'L1', cx: 100, cy: 120, lam: 0.5 }],
        skipped: [{ vertebra: 'L2', reason: 'existing non-LLM measurement draft' }],
        message: 'L2: existing non-LLM measurement draft',
      }),
    ];
    const ghosts = foldAgentGhosts(events);
    expect(ghosts).toHaveLength(2);
    expect(ghosts.find((g) => g.vertebra === 'L1')).toMatchObject({
      state: 'draft',
      transform: { cx: 100, cy: 120 },
    });
    expect(ghosts.find((g) => g.vertebra === 'L2')).toMatchObject({
      state: 'conflict',
      reason: 'existing non-LLM measurement draft',
    });
  });

  it('folds locate_vertebrae candidates into locate candidate ghosts with metrics', () => {
    const events: AgentToolEvent[] = [
      event(1, {
        action: 'locate',
        tool: 'locate_vertebrae',
        frame: 'f1.jpg',
        series: 'low',
        candidates: [
          {
            ...baseCandidate,
            vertebra: 'L1',
            cx: 280,
            cy: 320,
            angle_deg: 8,
            sign: 1,
            score: 0.61,
            confidence: 0.92,
            source: 'global_localizer',
          },
          {
            ...baseCandidate,
            vertebra: 'L2',
            cx: 290,
            cy: 430,
            angle_deg: 12,
            sign: 1,
            score: 0.35,
            confidence: 0.4,
            source: 'global_localizer',
          },
        ],
      }),
    ];
    const ghosts = foldAgentGhosts(events);
    expect(ghosts.map((ghost) => ghost.vertebra)).toEqual(['L1', 'L2']);
    expect(ghosts[0]).toMatchObject({
      frame: 'f1.jpg',
      series: 'low',
      state: 'candidate',
      action: 'locate',
      tool: 'locate_vertebrae',
      transform: {
        cx: 280,
        cy: 320,
        lam: 0.31,
        phi_deg: 0,
        angle_deg: 8,
        sign: 1,
      },
      score: 0.61,
      confidence: 0.92,
      source: 'global_localizer',
    });
    expect(ghosts[1]).toMatchObject({
      vertebra: 'L2',
      action: 'locate',
      score: 0.35,
      confidence: 0.4,
      transform: { angle_deg: 12, sign: 1 },
    });
  });

  it('maps tool names to locate and does not create ghosts for bone enhancement', () => {
    const events: AgentToolEvent[] = [
      event(1, {
        tool: 'locate_vertebrae',
        frame: 'f1.jpg',
        candidates: [baseCandidate],
      }),
      event(2, {
        action: 'observe_bone',
        tool: 'render_bone_enhanced',
        frame: 'f1.jpg',
        preview_version: 2,
      }),
    ];
    const ghosts = foldAgentGhosts(events);
    expect(ghosts).toHaveLength(1);
    expect(ghosts[0]).toMatchObject({
      vertebra: 'L3',
      state: 'candidate',
      action: 'locate',
      tool: 'locate_vertebrae',
    });
    expect(
      foldAgentGhosts([
        event(1, {
          action: 'observe_bone',
          tool: 'render_bone_enhanced',
          frame: 'f1.jpg',
          candidates: [baseCandidate],
        }),
      ]),
    ).toEqual([]);
  });

  it('safely ignores malformed or unknown payloads', () => {
    const events: AgentToolEvent[] = [
      event(1, { action: 'observe_frame', frame: 'f1.jpg', candidates: [{ vertebra: 'L3' } as never] }),
      event(2, { action: 'unknown_action', frame: 'f1.jpg', candidates: [baseCandidate] }),
      event(3, { action: 'propose', candidates: [baseCandidate] }),
      event(4, null),
      event(5, { action: 'propose', frame: 'f1.jpg', candidates: [null as never] }),
    ];
    expect(foldAgentGhosts(events)).toEqual([]);
  });
});

describe('event helpers and descriptions', () => {
  it('lists actionable events and finds the latest one', () => {
    const events: AgentToolEvent[] = [
      event(1, null, { kind: 'status', name: '' }),
      event(2, { action: 'propose', frame: 'f1.jpg', candidates: [baseCandidate] }),
      event(3, { action: 'observe_grid', frame: 'f1.jpg' }),
    ];
    expect(actionableEvents(events).map((item) => item.seq)).toEqual([2, 3]);
    expect(latestActionEvent(events)?.seq).toBe(3);
    expect(latestActionEvent([events[0]])).toBeNull();
  });

  it('summarizes actions in concise Chinese', () => {
    expect(
      describeAgentAction(
        event(1, {
          action: 'select_template',
          frame: 'f1.jpg',
          vertebra: 'L1',
          template_version: 1,
        }),
      ),
    ).toBe('选择模板 L1 v1');

    expect(
      describeAgentAction(
        event(2, {
          action: 'propose',
          frame: 'f1.jpg',
          candidates: [baseCandidate],
        }),
      ),
    ).toBe('放置 L3 (300,552) ×0.31 0°');

    expect(
      describeAgentAction(
        event(3, {
          action: 'transform',
          frame: 'f1.jpg',
          vertebra: 'L4',
          transform: { ...baseCandidate, vertebra: 'L4' },
          delta: { dx: 4, dy: -3, scale_factor: 0.96, rotate_deg: 3 },
        }),
      ),
    ).toBe('调整 L4 dx+4 dy-3 ×0.96 +3°');

    expect(
      describeAgentAction(
        event(4, {
          action: 'fit',
          frame: 'f1.jpg',
          vertebra: 'L3',
          transform: baseCandidate,
          fit: { score: 0.42 },
        }),
      ),
    ).toBe('拟合 L3 (score 0.42)');

    expect(
      describeAgentAction(
        event(5, {
          action: 'save_draft',
          frame: 'f1.jpg',
          candidates: [{ ...baseCandidate, vertebra: 'L1' }],
        }),
      ),
    ).toBe('保存草稿 L1');

    expect(
      describeAgentAction(
        event(6, {
          action: 'mark_missing',
          frame: 'f1.jpg',
          vertebra: 'S1',
          reason: 'endplate_not_visible',
        }),
      ),
    ).toBe('标记缺失 S1（终板不可见）');

    expect(
      describeAgentAction(
        event(7, null, { kind: 'tool', title: '自定义工具标题' }),
      ),
    ).toBe('自定义工具标题');

    expect(
      describeAgentAction(
        event(8, {
          action: 'locate',
          tool: 'locate_vertebrae',
          frame: 'f1.jpg',
          candidates: [
            { ...baseCandidate, vertebra: 'L1' },
            { ...baseCandidate, vertebra: 'L2' },
            { ...baseCandidate, vertebra: 'L3' },
          ],
        }),
      ),
    ).toBe('定位 3 个候选（L1、L2、L3）');

    expect(
      describeAgentAction(
        event(9, {
          action: 'locate',
          tool: 'locate_vertebrae',
          frame: 'f1.jpg',
          candidates: [],
          warnings: ['L5: low confidence; verify manually'],
        }),
      ),
    ).toBe('未定位到候选（L5: low confidence; verify manually）');

    expect(
      describeAgentAction(
        event(10, {
          action: 'observe_bone',
          tool: 'render_bone_enhanced',
          frame: 'f1.jpg',
        }),
      ),
    ).toBe('骨增强视图');
  });

  it('formats transform summaries', () => {
    expect(transformSummary({ cx: 300.4, cy: 552.2, lam: 0.312, phi_deg: 0 })).toBe(
      '(300,552) ×0.31 0°',
    );
    expect(transformSummary({ cx: 1, cy: 2, lam: 1, angle_deg: 12.3 })).toBe(
      '(1,2) ×1.00 12.3°',
    );
    expect(transformSummary(null)).toBe('');
  });
});

describe('timeline kinds, rounds and compact ghost helpers', () => {
  it('classifies action kinds and extracts optional 1-based rounds', () => {
    expect(agentActionKind(event(1, { action: 'read', frame: 'f1.jpg' }))).toBe('read');
    expect(
      agentActionKind(event(2, { action: 'select_template', frame: 'f1.jpg' })),
    ).toBe('render');
    expect(
      agentActionKind(event(3, { action: 'propose', frame: 'f1.jpg', candidates: [baseCandidate] })),
    ).toBe('candidate');
    expect(agentActionKind(event(4, { action: 'fit', frame: 'f1.jpg' }))).toBe('fit');
    expect(
      agentActionKind(event(5, { action: 'transform', frame: 'f1.jpg' })),
    ).toBe('adjust');
    expect(agentActionKind(event(6, { action: 'save_draft', frame: 'f1.jpg' }))).toBe('save');
    expect(
      agentActionKind(event(7, { action: 'mark_missing', frame: 'f1.jpg' })),
    ).toBe('missing');
    expect(
      agentActionKind(event(8, { action: 'save_draft', frame: 'f1.jpg', conflict: 'manual_draft' })),
    ).toBe('error');
    expect(agentActionKind(event(9, null, { kind: 'tool', title: 'raw' }))).toBe('other');
    expect(
      agentActionKind(
        event(10, {
          action: 'locate',
          tool: 'locate_vertebrae',
          frame: 'f1.jpg',
        }),
      ),
    ).toBe('locate');
    expect(
      agentActionKind(
        event(11, {
          action: 'observe_bone',
          tool: 'render_bone_enhanced',
          frame: 'f1.jpg',
        }),
      ),
    ).toBe('observe');

    expect(agentEventRound(event(1, { round: 2 }))).toBe(2);
    expect(agentEventRound(event(2, { round: 0 }))).toBeNull();
    expect(agentEventRound(event(3, { round: null }))).toBeNull();
    expect(agentEventRound(event(4, null))).toBeNull();
  });

  it('condenses ghost reasons while keeping unknown reasons short', () => {
    expect(conciseGhostReason('manual draft exists')).toBe('人工草稿');
    expect(conciseGhostReason('existing non-LLM measurement draft')).toBe('人工草稿');
    expect(conciseGhostReason('endplate_not_visible')).toBe('终板不可见');
    expect(conciseGhostReason('occluded')).toBe('遮挡');
    expect(conciseGhostReason('out_of_view')).toBe('出视野');
    expect(conciseGhostReason('a_very_long_custom_reason')).toBe('a_very_lo…');
    expect(conciseGhostReason(null)).toBeNull();
  });

  it('localizes missing reasons and translates common backend tool errors', () => {
    expect(formatMissingReason('out_of_view')).toBe('出视野');
    expect(formatMissingReason('endplate_not_visible')).toBe('终板不可见');
    expect(formatMissingReason('custom_code')).toBe('custom_code');
    expect(
      readableAgentError('this task only allows L3; refusing to write L1'),
    ).toBe('仅允许写入 L3（已拒绝 L1）');
    expect(readableAgentError('tool not available: save_drafts')).toBe(
      '工具不可用：save_drafts',
    );
    expect(
      readableAgentError(
        'refusing to overwrite confirmed annotation(s): L1: confirmed measurement; pass overwrite_confirmed=True to override explicitly',
      ),
    ).toBe('与已确认记录冲突');
    expect(readableAgentError('重复调用：render_frame 参数未变化')).toBe(
      '重复调用：render_frame 参数未变化',
    );
    expect(readableAgentError('已达到观察上限，请保存草稿或标记缺失')).toBe(
      '已达到观察上限，请保存草稿或标记缺失',
    );
    expect(readableAgentError('unknown vertebra:')).toBe(
      '缺少椎体参数（请提供 vertebra：L1–S1）',
    );
    expect(readableAgentError('unknown vertebra: XX')).toBe('未知椎体：XX');
  });

  it('formats durations, token counts and per-step timing labels', () => {
    expect(formatAgentDuration(12.34)).toBe('12.3s');
    expect(formatAgentDuration(0)).toBe('');
    expect(formatAgentDuration(null)).toBe('');
    expect(formatAgentTokens(275000)).toBe('27.5 万 tokens');
    expect(formatAgentTokens(1234)).toBe('1,234 tokens');
    expect(formatAgentTokens(0)).toBe('');
    expect(formatAgentMs(5200)).toBe('5.2s');
    expect(formatAgentMs(300)).toBe('0.3s');
    expect(formatAgentMs(12)).toBe('<0.1s');
    expect(formatAgentMs(0)).toBe('');
    expect(agentStepTiming({ model_ms: 5200, tool_ms: 300 })).toBe(
      '模型 5.2s · 工具 0.3s',
    );
    expect(agentStepTiming({ model_ms: 5200 })).toBe('模型 5.2s');
    expect(agentStepTiming({})).toBe('');
    expect(agentStepTiming(null)).toBe('');
  });

  it('hides only LLM measurements that overlap a replayed ghost vertebra', () => {
    const ghosts = new Set(['L3']);
    expect(shouldHideReplayMeasurement('llm', 'L3', ghosts)).toBe(true);
    expect(shouldHideReplayMeasurement('LLM_v2', 'L3', ghosts)).toBe(true);
    expect(shouldHideReplayMeasurement('manual', 'L3', ghosts)).toBe(false);
    expect(shouldHideReplayMeasurement('llm', 'L4', ghosts)).toBe(false);
    expect(shouldHideReplayMeasurement(undefined, 'L3', ghosts)).toBe(false);
  });
});
