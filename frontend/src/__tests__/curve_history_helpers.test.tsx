import { describe, expect, it } from 'vitest';
import {
  formatCurvePointAriaLabel,
} from '../lib/curves';
import {
  historyEntryContext,
  historyJumpConfirmMessage,
  requiresHistoryJumpConfirm,
} from '../lib/history';

describe('curve helper fixes', () => {
  it('builds accessible point labels with frame, vertebra, metric, state and QC issues', () => {
    const point = {
      frame: 'f001.jpg',
      vertebra: 'L1',
      value: 12,
      reviewState: 'confirmed' as const,
    };
    const label = formatCurvePointAriaLabel(point, 'angle', []);
    expect(label).toContain('f001.jpg');
    expect(label).toContain('L1');
    expect(label).toContain('角度 12.0°');
    expect(label).toContain('已确认');
    expect(label).toContain('质控疑点：无');

    const withIssue = formatCurvePointAriaLabel(
      { ...point, value: 0.9, reviewState: 'draft' },
      'lam',
      ['边缘贴合低', '角度跳变'],
    );
    expect(withIssue).toContain('λ 0.900');
    expect(withIssue).toContain('草稿');
    expect(withIssue).toContain('质控疑点：边缘贴合低、角度跳变');
  });
});

describe('history helper fixes', () => {
  it('formats entry context only from present series/frame', () => {
    expect(historyEntryContext({ series: '高剂量X线', frame: 'R01.jpg' })).toBe(
      '高剂量X线 · R01.jpg',
    );
    expect(historyEntryContext({ series: null, frame: 'R02.jpg' })).toBe('R02.jpg');
    expect(historyEntryContext({ series: '高剂量X线', frame: null })).toBe('高剂量X线');
    expect(historyEntryContext({ series: null, frame: null })).toBeNull();
  });

  it('requires confirmation for multi-step or initial jumps and describes direction', () => {
    expect(requiresHistoryJumpConfirm(1, 2)).toBe(false);
    expect(requiresHistoryJumpConfirm(3, 2)).toBe(false);
    expect(requiresHistoryJumpConfirm(0, 2)).toBe(true);
    expect(requiresHistoryJumpConfirm(4, 2)).toBe(true);

    expect(historyJumpConfirmMessage(0, 3, '初始状态')).toBe(
      '将撤回 3 步，跳到：初始状态；之后仍可通过重做恢复，直到产生新操作。',
    );
    expect(historyJumpConfirmMessage(4, 2, '第 4 步')).toContain('将重做 2 步');
    expect(historyJumpConfirmMessage(4, 2, '第 4 步')).toContain('跳到：第 4 步');
  });
});
