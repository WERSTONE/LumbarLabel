import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import {
  ApiError,
  fallbackExportFilename,
  fetchQc,
  initializeApiConfig,
  safeErrorMessage,
} from '../api/client';
import {
  dedupeAgentWarnings,
  effectiveAgentStatus,
  foldAgentEvents,
} from '../lib/agentRun';
import {
  formatQcMessage,
  formatQcReference,
  qcValueColumnLabel,
  validateRepeatId,
} from '../state';
import type { AgentJobSnapshot } from '../api/types';

vi.mock('@tauri-apps/api/core', () => ({ invoke: vi.fn() }));

function mockResponse(body: unknown) {
  return {
    ok: true,
    status: 200,
    statusText: 'OK',
    text: async () => JSON.stringify(body),
  } as unknown as Response;
}

beforeEach(async () => {
  delete (window as unknown as Record<string, unknown>).__TAURI_INTERNALS__;
  delete (window as unknown as Record<string, unknown>).__TAURI__;
  await initializeApiConfig();
});

afterEach(() => {
  vi.unstubAllGlobals();
});

describe('repeat ID validation', () => {
  it('accepts contract characters up to 64 chars and rejects unsafe values', () => {
    expect(validateRepeatId('R2')).toBeNull();
    expect(validateRepeatId('bl.k-1_2')).toBeNull();
    expect(validateRepeatId('a'.repeat(64))).toBeNull();
    expect(validateRepeatId('')).not.toBeNull();
    expect(validateRepeatId('a'.repeat(65))).not.toBeNull();
    expect(validateRepeatId('bad id')).toContain('仅支持');
    expect(validateRepeatId('../R1')).not.toBeNull();
  });
});

describe('QC labels/helpers', () => {
  it('uses accurate value headers and localizes edge references', () => {
    expect(qcValueColumnLabel([{ kind: 'angle_jump' }])).toBe('跳变幅度');
    expect(qcValueColumnLabel([{ kind: 'low_edge_score' }])).toBe('边缘贴合得分');
    expect(qcValueColumnLabel([{ kind: 'angle_jump' }, { kind: 'sign_flip' }])).toContain(
      '数值',
    );
    expect(formatQcReference('edge>=0.5')).toBe('边缘贴合≥0.5');
    expect(formatQcReference('edge_score')).toBe('边缘贴合');
    expect(formatQcMessage({ kind: 'angle_jump', reference: 'edge>=0.5', message: 'edge>=0.5' })).toBe('—');
    expect(formatQcMessage({ kind: 'angle_jump', reference: 'max', message: '角度变化过大' })).toBe(
      '角度变化过大',
    );
  });
});

describe('confirmed conflict error mapping', () => {
  it('maps 409 and validation errors to actionable Chinese', () => {
    const conflict = safeErrorMessage(new ApiError(409, 'refusing to overwrite confirmed annotation', 'pass overwrite_confirmed=true'));
    expect(conflict).toContain('已确认');
    expect(conflict).toContain('不会被自动改写');
    expect(conflict).not.toContain('overwrite_confirmed');
    expect(safeErrorMessage(new ApiError(400, 'bad request'))).toContain('参数无效');
  });
});

describe('export fallback filenames', () => {
  it('distinguishes CSV/LabelMe/branches/all and confirmed variants', () => {
    const names = [
      fallbackExportFilename('0001', 'csv'),
      fallbackExportFilename('0001', 'labelme'),
      fallbackExportFilename('0001', 'branches'),
      fallbackExportFilename('0001', 'all'),
    ];
    expect(new Set(names).size).toBe(4);
    expect(names[0]).toContain('measurements');
    expect(names[1]).toContain('labelme');
    expect(names[2]).toContain('branches');
    expect(fallbackExportFilename('0001', 'all', true)).toContain('confirmed');
    const chinese = fallbackExportFilename('高剂量X线', 'all');
    expect(chinese).toContain('高剂量X线');
    expect(chinese).toContain('_all.zip');
    expect(fallbackExportFilename('a/b:c*', 'csv')).toContain('a_b_c_');
  });
});

describe('fetchQc scope parameters', () => {
  it('forwards series and repeat with limit default 1000', async () => {
    const fetchMock = vi.fn(async (_url: string) => mockResponse({ subject: '0001', count: 0, issues: [] }));
    vi.stubGlobal('fetch', fetchMock);
    await fetchQc({ subject: '0001', series: 'high', repeat: 'R2' });
    const url = fetchMock.mock.calls[0][0] as string;
    expect(url).toContain('subject=0001');
    expect(url).toContain('limit=1000');
    expect(url).toContain('series=high');
    expect(url).toContain('repeat=R2');
  });
});

function makeJob(overrides: Partial<AgentJobSnapshot> = {}): AgentJobSnapshot {
  return {
    id: 'j1',
    subject: '0001',
    series: 'high',
    frame: 'f1',
    repeat: null,
    task: 'annotate_frame',
    vertebra: null,
    status: 'completed',
    created_at: 1,
    started_at: 1,
    finished_at: 2,
    step: 12,
    max_steps: 12,
    cancel_requested: false,
    progress: 1,
    events: [],
    next_seq: 0,
    result: {
      drafts: [],
      missing: [],
      warnings: [],
      message: '',
      usage: { prompt_tokens: 0, completion_tokens: 0, total_tokens: 0 },
      history_recorded: false,
      history_label: null,
    },
    error: null,
    preview_version: 0,
    has_preview: false,
    ...overrides,
  };
}

describe('agent run view helpers', () => {
  it('distinguishes partial jobs that hit the step limit', () => {
    expect(
      effectiveAgentStatus(
        makeJob({ status: 'completed', step: 12, max_steps: 12, step_limit_reached: true }),
      ),
    ).toBe('partial');
    expect(
      effectiveAgentStatus(
        makeJob({ status: 'completed', step: 12, max_steps: 12, step_limit_reached: false }),
      ),
    ).toBe('completed');
    expect(effectiveAgentStatus(makeJob({ status: 'completed', step: 5, max_steps: 12 }))).toBe(
      'completed',
    );
    expect(effectiveAgentStatus(makeJob({ status: 'partial', step: 3, max_steps: 12 }))).toBe(
      'partial',
    );
    expect(effectiveAgentStatus(makeJob({ status: 'failed' }))).toBe('failed');
  });

  it('dedupes warnings and folds consecutive repeated events', () => {
    expect(dedupeAgentWarnings(['达到步骤上限', '达到步骤上限', '其他'])).toEqual([
      '达到步骤上限',
      '其他',
    ]);
    const folded = foldAgentEvents([
      { seq: 1, kind: 'tool', name: 'get_context', title: '读取', detail: 'a', status: 'done', time: 1 },
      { seq: 2, kind: 'tool', name: 'get_context', title: '读取', detail: 'a', status: 'done', time: 2 },
      { seq: 3, kind: 'tool', name: 'get_frame', title: '取帧', detail: 'b', status: 'done', time: 3 },
    ]);
    expect(folded).toHaveLength(2);
    expect(folded[0].count).toBe(2);
    expect(folded[1].event.name).toBe('get_frame');
  });
});
