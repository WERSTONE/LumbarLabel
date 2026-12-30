import { describe, expect, it } from 'vitest';
import type { ContextResponse, FrameInfo, TemplateVariant } from '../api/types';
import {
  branchColor,
  branchLabel,
  filterFrames,
  formatQcValue,
  frameDraftCounts,
  repeatScopeSuffix,
  nextRepeatId,
  imageDisplayOptions,
  normalizeBranches,
  normalizeHistory,
  normalizeRepeatIds,
  parseTemplateSource,
  qcKindLabel,
  templateArcEndpoints,
  frameStats,
  isTemplateMismatch,
  normalizeContext,
  resolveTemplateVariant,
  updateFrameStatus,
  variantLabel,
} from '../state';

function makeTemplate(overrides: Partial<TemplateVariant> = {}): TemplateVariant {
  return {
    version: 1,
    source_image: 'D:/data/0001/high_dose/D01.jpg',
    active: true,
    angle_deg: 12,
    sign: 1,
    area_px2: 1000,
    linear_size_px: 31.6,
    centroid: [50, 60],
    contour: [
      [40, 50],
      [60, 50],
      [60, 70],
      [40, 70],
    ],
    endplate: {
      angle_deg: 12,
      sign: 1,
      arc_points: [
        [40, 50],
        [50, 50],
        [60, 50],
      ],
    },
    ...overrides,
  };
}

function makeContext(overrides: Record<string, unknown> = {}): ContextResponse {
  return {
    subject: '0001',
    series: 'low_dose',
    frame: 'f0001.jpg',
    frame_index: 0,
    frame_count: 3,
    templates: {},
    frame_detail: {
      width: 512,
      height: 512,
      image: 'f0001.jpg',
      vertebrae: {},
      missing: {},
    },
    ...overrides,
  } as ContextResponse;
}

describe('normalizeContext', () => {
  it('fills defaults, derives frame status and unrecorded vertebrae', () => {
    const normalized = normalizeContext(
      makeContext({
        templates: {
          L3: [makeTemplate({ active: false, version: 2 }), makeTemplate({ active: true })],
        },
        frame_detail: {
          width: 100,
          height: 200,
          image: 'f0001.jpg',
          vertebrae: {
            L3: {
              contour: [[0, 0], [4, 0], [4, 4], [0, 4]],
              centroid: [2, 2],
              angle_deg: 5,
              sign: 1,
              area_px2: 16,
              review_state: 'draft',
            },
          },
          missing: {
            L5: { reason: 'occluded', position: 'missing', direction: 'missing' },
          },
        },
      }),
    );
    expect(normalized.frame_status).toBe('draft');
    expect(normalized.unrecorded).toEqual(['L1', 'L2', 'L4', 'S1']);
    expect(normalized.templates?.L3).toHaveLength(2);
    expect(normalized.templates?.L3?.[0].vertebra).toBe('L3');
    expect(normalized.templates?.L3?.[0].active).toBe(false);
    expect(normalized.templates?.L3?.[0].endplate?.arc_points).toHaveLength(3);
    expect(normalized.frame_detail?.vertebrae?.L3?.review_state).toBe('draft');
    expect(normalized.frame_detail?.vertebrae?.L3?.position_status).toBe('measured');
    expect(normalized.frame_detail?.missing?.L5?.review_state).toBe('confirmed');
    expect(normalized.image_size).toEqual([100, 200]);
  });

  it('derives confirmed/partial when the API omits frame_status', () => {
    const base = {
      width: 100,
      height: 100,
      image: 'x.jpg',
    };
    const partial = normalizeContext(
      makeContext({
        frame_detail: {
          ...base,
          vertebrae: {
            L1: {
              contour: [[0, 0], [1, 0], [1, 1]],
              centroid: [0.5, 0.4],
              angle_deg: 0,
              sign: 1,
              area_px2: 0.5,
              review_state: 'confirmed',
            },
          },
        },
      }),
    );
    expect(partial.frame_status).toBe('partial');
    const full: Record<string, unknown> = {};
    for (const level of ['L1', 'L2', 'L3', 'L4', 'L5', 'S1']) {
      full[level] = {
        contour: [[0, 0], [1, 0], [1, 1]],
        centroid: [0.5, 0.4],
        angle_deg: 0,
        sign: 1,
        area_px2: 0.5,
      };
    }
    const confirmed = normalizeContext(
      makeContext({ frame_detail: { ...base, vertebrae: full } }),
    );
    expect(confirmed.frame_status).toBe('confirmed');
    expect(confirmed.unrecorded).toEqual([]);
  });

  it('normalizes optional branches from context or series_meta', () => {
    const normalized = normalizeContext(
      makeContext({
        series_meta: {
          branches: [{ action: 'flexion', phase: 'outbound', start: 'a.jpg', end: 'b.jpg' }],
        },
      }),
    );
    expect(normalized.branches).toHaveLength(1);
    expect(branchLabel(normalized.branches![0])).toBe('前屈去程');
    expect(branchColor(normalized.branches![0])).toBe('#0a84ff');
  });
});

describe('template resolution and mismatch', () => {
  const active = makeTemplate({ version: 1, active: true, source_image: 'A.jpg' });
  const other = makeTemplate({ version: 2, active: false, source_image: 'B.jpg' });

  it('prefers matching local choice, then API active, then first variant', () => {
    expect(resolveTemplateVariant([active, other], null)?.version).toBe(1);
    expect(
      resolveTemplateVariant([active, other], { source_image: 'B.jpg', version: 2 })?.version,
    ).toBe(2);
    // Stale local version falls back to same source if available, else active.
    expect(
      resolveTemplateVariant([active, other], { source_image: 'B.jpg', version: 9 })?.version,
    ).toBe(2);
    expect(
      resolveTemplateVariant([active, other], { source_image: 'gone.jpg', version: 1 })?.version,
    ).toBe(1);
    expect(resolveTemplateVariant([], null)).toBeNull();
  });

  it('detects measurement/template version and source mismatch', () => {
    const measurement = {
      contour: [],
      centroid: [0, 0] as [number, number],
      angle_deg: 0,
      sign: 1,
      area_px2: 1,
      template_version: 2,
      template_source: 'B.jpg',
    };
    expect(isTemplateMismatch(measurement, other)).toBe(false);
    expect(isTemplateMismatch(measurement, active)).toBe(true);
    expect(
      isTemplateMismatch({ ...measurement, template_source: '' }, other),
    ).toBe(false);
    expect(
      isTemplateMismatch({ ...measurement, template_version: 1 }, active),
    ).toBe(true);
    expect(
      isTemplateMismatch(
        { ...measurement, template_source: 'dir\\B.jpg' },
        { ...other, source_image: 'dir/B.jpg' },
      ),
    ).toBe(false);
    expect(isTemplateMismatch(null, active)).toBe(false);
  });

  it('formats variant labels using the source basename', () => {
    expect(variantLabel(makeTemplate({ source_image: 'D:/x/high_dose/D01.jpg', version: 3 }))).toBe(
      'D01.jpg · v3',
    );
  });
});

describe('frame transforms and stats', () => {
  const frames: FrameInfo[] = [
    { name: 'D01_f0001.jpg', stem: 'D01_f0001', status: 'confirmed' },
    { name: 'D01_f0002.jpg', stem: 'D01_f0002', status: 'partial' },
    { name: 'D02_f0100.jpg', stem: 'D02_f0100', status: 'draft' },
  ];

  it('filters by name/stem and incomplete status', () => {
    expect(filterFrames(frames, 'f000', false).map((f) => f.name)).toEqual([
      'D01_f0001.jpg',
      'D01_f0002.jpg',
    ]);
    expect(filterFrames(frames, 'D02', false).map((f) => f.name)).toEqual(['D02_f0100.jpg']);
    expect(filterFrames(frames, '', true).map((f) => f.name)).toEqual([
      'D01_f0002.jpg',
      'D02_f0100.jpg',
    ]);
    expect(filterFrames(frames, 'missing', false)).toEqual([]);
  });

  it('updates a single frame status immutably', () => {
    const next = updateFrameStatus(frames, 'D01_f0002.jpg', 'confirmed');
    expect(next).not.toBe(frames);
    expect(next[1].status).toBe('confirmed');
    expect(frames[1].status).toBe('partial');
    expect(updateFrameStatus(frames, 'D01_f0002.jpg', 'partial')).toBe(frames);
    expect(updateFrameStatus(frames, 'unknown.jpg', 'draft')).toBe(frames);
  });

  it('matches the displayed padded frame number in search', () => {
    const named: FrameInfo[] = [
      { name: 'R01.jpg', stem: 'R01', status: 'confirmed' },
      { name: 'R02.jpg', stem: 'R02', status: 'none' },
      { name: 'R03.jpg', stem: 'R03', status: 'none' },
    ];
    expect(filterFrames(named, '002', false).map((f) => f.name)).toEqual(['R02.jpg']);
    expect(filterFrames(named, '3', false).map((f) => f.name)).toEqual(['R03.jpg']);
  });

  it('filters AI draft frames and updates draft counts', () => {
    const withAi: FrameInfo[] = [
      { ...frames[0], ai_drafts: 0, drafts: 0 },
      { ...frames[1], ai_drafts: 2, drafts: 3 },
      { ...frames[2], ai_drafts: 1, drafts: 1 },
    ];
    expect(filterFrames(withAi, '', false, true).map((f) => f.name)).toEqual([
      'D01_f0002.jpg',
      'D02_f0100.jpg',
    ]);
    expect(
      filterFrames(withAi, 'D01', false, true).map((f) => f.name),
    ).toEqual(['D01_f0002.jpg']);
    const updated = updateFrameStatus(withAi, 'D01_f0001.jpg', 'draft', {
      drafts: 1,
      ai_drafts: 1,
    });
    expect(updated[0]).toMatchObject({ status: 'draft', drafts: 1, ai_drafts: 1 });
    expect(updateFrameStatus(withAi, 'D01_f0001.jpg', 'confirmed', { drafts: 0, ai_drafts: 0 })[0].drafts).toBe(0);
  });

  it('summarizes measured/missing/draft/unrecorded', () => {
    const context = normalizeContext(
      makeContext({
        frame_detail: {
          width: 100,
          height: 100,
          image: 'x.jpg',
          vertebrae: {
            L1: {
              contour: [[0, 0], [1, 0], [1, 1]],
              centroid: [0.5, 0.4],
              angle_deg: 0,
              sign: 1,
              area_px2: 0.5,
              review_state: 'draft',
            },
            L2: {
              contour: [[0, 0], [1, 0], [1, 1]],
              centroid: [0.5, 0.4],
              angle_deg: 0,
              sign: 1,
              area_px2: 0.5,
              review_state: 'confirmed',
            },
          },
          missing: {
            L3: { reason: 'blurred', review_state: 'confirmed' },
          },
        },
      }),
    );
    const stats = frameStats(context);
    expect(stats.recorded).toBe(3);
    expect(stats.measured).toBe(2);
    expect(stats.missing).toBe(1);
    expect(stats.drafts).toBe(1);
    expect(stats.unrecorded).toEqual(['L4', 'L5', 'S1']);
    expect(frameStats(null).recorded).toBe(0);
  });
});

describe('phase 2 helpers', () => {
  it('parses template source paths into series/frame', () => {
    expect(parseTemplateSource('高剂量X线/R01.jpg')).toEqual({
      series: '高剂量X线',
      frame: 'R01.jpg',
    });
    expect(parseTemplateSource('D:/x/high_dose/R01.jpg')).toEqual({
      series: 'D:/x/high_dose',
      frame: 'R01.jpg',
    });
    expect(parseTemplateSource('R01.jpg')).toEqual({ series: null, frame: 'R01.jpg' });
  });

  it('recovers template arc endpoints and long-arc flag', () => {
    const template = makeTemplate({
      contour: [
        [0, 0],
        [10, 0],
        [10, 10],
        [0, 10],
      ],
      endplate: {
        angle_deg: 0,
        sign: 1,
        arc_indices: [0, 3, 2],
        arc_points: [
          [0, 0],
          [0, 10],
          [10, 10],
        ],
      },
    });
    expect(templateArcEndpoints(template)).toEqual({ start: 0, end: 2, long: true });
    const shortTemplate = makeTemplate({
      contour: template.contour,
      endplate: {
        angle_deg: 0,
        sign: 1,
        arc_indices: [0, 1, 2],
        arc_points: template.endplate!.arc_points,
      },
    });
    expect(templateArcEndpoints(shortTemplate)).toEqual({ start: 0, end: 2, long: false });
    expect(templateArcEndpoints(makeTemplate({ endplate: undefined }))).toBeNull();
  });

  it('normalizes repeat ids, branches and next repeat id', () => {
    expect(normalizeRepeatIds(['R2', ' R3 ', '', 4, 'R2'])).toEqual(['R2', 'R3']);
    expect(nextRepeatId([])).toBe('R2');
    expect(nextRepeatId(['R2', 'R4'])).toBe('R5');
    const branches = normalizeBranches([
      { action: 'flexion', phase: 'outbound', start: 'f1', end: 'f5', label: '前屈去程' },
      null,
      { start: 'f2' },
    ]);
    expect(branches).toHaveLength(2);
    expect(branches[0].label).toBe('前屈去程');
    expect(branches[1]).toMatchObject({ action: 'other', phase: 'whole', start: 'f2', end: '' });
  });

  it('normalizes previous-frame annotations for onion skin', () => {
    const context = normalizeContext(
      makeContext({
        previous_frame: 'f0000.jpg',
        previous_annotations: {
          L2: {
            contour: [[0, 0], [4, 0], [4, 4], [0, 4]],
            centroid: [2, 2],
            angle_deg: 5,
            sign: 1,
            area_px2: 16,
            review_state: 'draft',
          },
        },
      }),
    );
    expect(context.previous_frame).toBe('f0000.jpg');
    expect(context.previous_annotations?.L2.centroid).toEqual([2, 2]);
    expect(context.previous_annotations?.L2.review_state).toBe('draft');
    expect(normalizeContext(makeContext()).previous_frame).toBeNull();
    expect(normalizeContext(makeContext()).previous_annotations).toEqual({});
  });

  it('counts drafts and AI drafts from frame detail', () => {
    expect(
      frameDraftCounts({
        vertebrae: {
          L2: { source: 'web', review_state: 'draft' } as never,
          L3: { source: 'llm:test', review_state: 'draft' } as never,
          L4: { source: 'llm:test', review_state: 'confirmed' } as never,
        },
        missing: {
          L5: { source: 'llm:test', review_state: 'draft' } as never,
        },
      }),
    ).toEqual({ drafts: 3, ai_drafts: 2 });
  });

  it('normalizes context repeat metadata', () => {
    const context = normalizeContext(
      makeContext({
        active_repeat: 'R2',
        repeat_ids: ['R2', 'R3'],
      }),
    );
    expect(context.active_repeat).toBe('R2');
    expect(context.repeat_ids).toEqual(['R2', 'R3']);
    const plain = normalizeContext(makeContext());
    expect(plain.active_repeat).toBeNull();
    expect(plain.repeat_ids).toEqual([]);
  });

  it('normalizes history metadata from context responses', () => {
    const context = normalizeContext(
      makeContext({
        history: {
          can_undo: true,
          can_redo: false,
          undo_label: '保存 L2',
          redo_label: null,
          undo_count: 2,
          redo_count: 0,
        },
      }),
    );
    expect(context.history).toEqual({
      can_undo: true,
      can_redo: false,
      undo_label: '保存 L2',
      redo_label: null,
      undo_count: 2,
      redo_count: 0,
    });
    expect(normalizeHistory(null)).toEqual({});
    expect(normalizeHistory({ can_undo: 'yes', undo_count: 'x' })).toMatchObject({
      can_undo: false,
      can_redo: false,
      undo_count: 0,
      redo_count: 0,
    });
  });

  it('maps image processing presets to backend query options', () => {
    expect(imageDisplayOptions('enhanced')).toEqual({
      enhance: true,
      denoise: false,
      temporal_window: 0,
    });
    expect(imageDisplayOptions('denoised')).toEqual({
      enhance: true,
      denoise: true,
      temporal_window: 0,
    });
    expect(imageDisplayOptions('temporal3')).toEqual({
      enhance: true,
      denoise: false,
      temporal_window: 3,
    });
    expect(imageDisplayOptions('temporal8')).toEqual({
      enhance: true,
      denoise: false,
      temporal_window: 8,
    });
    expect(imageDisplayOptions('plain')).toEqual({
      enhance: false,
      denoise: false,
      temporal_window: 0,
    });
  });

  it('formats QC values by issue kind', () => {
    expect(qcKindLabel('angle_jump')).toBe('角度跳变');
    expect(formatQcValue({ kind: 'angle_jump', value: 12.34 })).toBe('12.3°');
    expect(formatQcValue({ kind: 'centroid_shift', value: 41.6 })).toBe('42 px');
    expect(formatQcValue({ kind: 'lambda_jump', value: 1.2 })).toBe('×1.200');
    expect(formatQcValue({ kind: 'low_edge_score', value: 0.123 })).toBe('0.12');
    expect(formatQcValue({ kind: 'sign_flip', value: 180 })).toBe('反向');
  });
});

describe('repeat scope labels', () => {
  it('formats repeat suffixes for toasts and action labels', () => {
    expect(repeatScopeSuffix(null)).toBe('');
    expect(repeatScopeSuffix(undefined)).toBe('');
    expect(repeatScopeSuffix('R2')).toBe('（盲标 R2）');
  });
});
