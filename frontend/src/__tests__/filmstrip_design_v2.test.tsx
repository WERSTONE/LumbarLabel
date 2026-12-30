import { afterEach, describe, expect, it, vi } from 'vitest';
import type { BranchRecord, FrameInfo } from '../api/types';
import { Filmstrip } from '../components/Filmstrip';
import { click, render } from './test_utils';

function makeFrames(count: number): FrameInfo[] {
  return Array.from({ length: count }, (_, index) => ({
    name: `f${index + 1}.jpg`,
    stem: `f${index + 1}`,
    status: index % 2 === 0 ? 'confirmed' : 'none',
  }));
}

const branches: BranchRecord[] = [
  { action: 'a', phase: 'outbound', start: 'f1', end: 'f3', label: '分支一' },
  { action: 'b', phase: 'outbound', start: 'f2', end: 'f5', label: '分支二' },
  { action: 'c', phase: 'return', start: 'f4', end: 'f7', label: '分支三' },
  { action: 'd', phase: 'whole', start: 'f6', end: 'f9', label: '分支四' },
];

afterEach(() => {
  document.body.innerHTML = '';
});

describe('Filmstrip design v2 structure', () => {
  it('removes the stacked branch track while keeping compact branch navigation', () => {
    const onSelectFrame = vi.fn();
    const frames = makeFrames(10);
    const { unmount } = render(
      <Filmstrip
        subject="0001"
        series="high"
        frames={frames}
        currentFrame="f5.jpg"
        context={null}
        branches={branches}
        onSelectFrame={onSelectFrame}
      />,
    );

    expect(document.querySelector('.film-branch-track')).toBeNull();
    expect(document.querySelector('.branch-bar')).toBeNull();
    expect(document.body.textContent).not.toContain('分支轨道');

    const chipContainer = document.querySelector('.film-branch-chips');
    expect(chipContainer).not.toBeNull();
    const chips = Array.from(
      document.querySelectorAll<HTMLButtonElement>('.film-branch-chips .branch-chip'),
    );
    expect(chips).toHaveLength(3);
    expect(chips.map((chip) => chip.textContent?.trim())).toEqual([
      '分支一',
      '分支二',
      '分支三',
    ]);
    expect(chips[0].type).toBe('button');
    expect(chips[0].querySelector('.branch-dot')).not.toBeNull();
    expect(chips[0].getAttribute('title')).toContain('分支一');
    expect(chips[0].getAttribute('title')).toContain('f1.jpg');

    const currentBranch = document.querySelector('.film-current-branch');
    expect(currentBranch?.textContent).toBe('分支二 / 分支三');
    expect(chips[1].getAttribute('aria-current')).toBe('true');
    expect(chips[2].getAttribute('aria-current')).toBe('true');
    expect(chips[0].getAttribute('aria-current')).toBeNull();

    click(chips[0]);
    expect(onSelectFrame).toHaveBeenCalledWith('f1.jpg');

    // Branch jumping remains available without the optional manage action.
    expect(document.querySelector('.film-manage-btn')).toBeNull();
    unmount();
  });

  it('keeps frame status, AI badge, branch stripes and header controls accessible', () => {
    const frames: FrameInfo[] = [
      { name: 'f1.jpg', stem: 'f1', status: 'confirmed', ai_drafts: 2 },
      { name: 'f2.jpg', stem: 'f2', status: 'none' },
      { name: 'f3.jpg', stem: 'f3', status: 'confirmed' },
    ];
    const onManageBranches = vi.fn();
    const onToggleCollapsed = vi.fn();
    const { unmount } = render(
      <Filmstrip
        subject="0001"
        series="high"
        frames={frames}
        currentFrame="f1.jpg"
        context={null}
        branches={[{ ...branches[0], end: 'f2' }]}
        onSelectFrame={vi.fn()}
        onManageBranches={onManageBranches}
        onToggleCollapsed={onToggleCollapsed}
      />,
    );

    expect(document.querySelector('.film-header .section-label')?.textContent).toBe(
      '帧序列',
    );
    expect(document.querySelector('.film-series')?.textContent).toBe('high');

    const activeWrap = document.querySelector('.film-cell-wrap[data-frame="f1.jpg"]');
    const active = activeWrap?.querySelector<HTMLButtonElement>('.film-cell.is-active');
    expect(active).not.toBeNull();
    expect(active?.getAttribute('aria-current')).toBe('true');
    expect(active?.getAttribute('aria-label')).toBe(
      '第 1 帧 f1.jpg · 已确认 · 2 条 AI 草稿',
    );
    expect(active?.querySelector('.film-dot')).not.toBeNull();
    expect(active?.querySelector('.film-ai-tag')?.textContent).toBe('AI');
    expect(active?.querySelectorAll('.film-cell-branches i').length).toBeGreaterThan(0);

    const inactiveWrap = document.querySelector('.film-cell-wrap[data-frame="f3.jpg"]');
    expect(inactiveWrap?.querySelector('.film-cell.is-active')).toBeNull();
    expect(inactiveWrap?.querySelector('.film-dot')).not.toBeNull();
    expect(inactiveWrap?.querySelector('.film-cell-branches')).toBeNull();

    const manage = document.querySelector<HTMLButtonElement>('.film-manage-btn');
    expect(manage?.textContent?.trim()).toBe('分支');
    expect(manage?.getAttribute('aria-label')).toBe('管理动作分支');
    click(manage);
    expect(onManageBranches).toHaveBeenCalledTimes(1);

    const collapse = document.querySelector<HTMLButtonElement>('.film-collapse-btn');
    expect(collapse?.getAttribute('aria-expanded')).toBe('true');
    expect(collapse?.getAttribute('aria-label')).toBe('收起帧序列');
    click(collapse);
    expect(onToggleCollapsed).toHaveBeenCalledTimes(1);

    const progress = document.querySelector('.film-progress');
    expect(progress?.getAttribute('aria-valuenow')).toBe('2');
    expect(progress?.getAttribute('aria-valuemax')).toBe('3');
    expect(progress?.querySelector<HTMLElement>('span')?.style.width).toBe('67%');
    expect(document.querySelector('.film-count')?.textContent).toContain('已确认 2/3');

    unmount();
  });

  it('omits branch navigation when there are no branches and keeps collapsed header', () => {
    const frames = makeFrames(6);
    const { unmount } = render(
      <Filmstrip
        subject="0001"
        series="high"
        frames={frames}
        currentFrame="f1.jpg"
        context={null}
        collapsed
        onToggleCollapsed={vi.fn()}
        onSelectFrame={vi.fn()}
      />,
    );

    expect(document.querySelector('.film-branch-chips')).toBeNull();
    expect(document.querySelector('.film-current-branch')).toBeNull();
    expect(document.querySelector('.film-scroll')).toBeNull();
    expect(document.querySelectorAll('.film-cell-wrap')).toHaveLength(0);
    expect(document.querySelector('.film-header')).not.toBeNull();
    expect(document.querySelector('.film-count')?.textContent).toContain('已确认');
    const collapse = document.querySelector<HTMLButtonElement>('.film-collapse-btn');
    expect(collapse?.getAttribute('aria-expanded')).toBe('false');
    expect(collapse?.getAttribute('aria-label')).toBe('展开帧序列');

    unmount();
  });
});
