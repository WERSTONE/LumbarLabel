import { afterEach, describe, expect, it, vi } from 'vitest';
import { AgentLiveBar } from '../components/AgentLiveBar';
import { click, findButton, render } from './test_utils';

afterEach(() => {
  document.body.innerHTML = '';
});

describe('AgentLiveBar', () => {
  it('renders a compact structure with truncatable summary and no-wrap actions', () => {
    const onPause = vi.fn();
    const onViewFrame = vi.fn();
    const onTakeover = vi.fn();
    const { unmount } = render(
      <AgentLiveBar
        statusLabel="AI 正在处理"
        frame="f0003.jpg"
        summary="步骤 3/12 · 观察帧 f0003.jpg"
        canViewFrame
        onViewFrame={onViewFrame}
        onPause={onPause}
        onTakeover={onTakeover}
      />,
    );
    const bar = document.querySelector('.agent-live-bar');
    expect(bar).not.toBeNull();
    expect(bar?.getAttribute('aria-label')).toBe('AI 状态：AI 正在处理');
    expect(bar?.querySelector('.agent-live-status .agent-live-label')?.textContent).toBe(
      'AI 正在处理',
    );
    expect(bar?.querySelector('.agent-live-frame')?.textContent).toBe('f0003.jpg');
    const summary = bar?.querySelector('.agent-live-summary');
    expect(summary?.textContent).toBe('步骤 3/12 · 观察帧 f0003.jpg');
    expect(summary?.getAttribute('title')).toBe(
      'f0003.jpg · 步骤 3/12 · 观察帧 f0003.jpg',
    );
    expect(bar?.querySelector('.agent-live-actions')).not.toBeNull();
    expect(bar?.querySelectorAll('.agent-live-actions .btn')).toHaveLength(3);
    click(findButton('查看'));
    expect(onViewFrame).toHaveBeenCalledTimes(1);
    click(findButton('暂停'));
    expect(onPause).toHaveBeenCalledTimes(1);
    click(findButton('接管'));
    expect(onTakeover).toHaveBeenCalledTimes(1);
    unmount();
  });

  it('switches to resume when paused and disables pause while pending', () => {
    const onResume = vi.fn();
    const first = render(
      <AgentLiveBar
        statusLabel="AI 已暂停"
        paused
        summary="步骤 2/12 · 已暂停"
        onResume={onResume}
      />,
    );
    expect(document.querySelector('.agent-live-status.is-paused')).not.toBeNull();
    click(findButton('继续'));
    expect(onResume).toHaveBeenCalledTimes(1);
    first.unmount();

    const second = render(
      <AgentLiveBar
        statusLabel="AI 暂停中…"
        pausing
        pausePending
        pauseDisabled
        summary="步骤 2/12 · 等待步骤结束"
        onPause={vi.fn()}
      />,
    );
    expect(document.querySelector('.agent-live-status.is-pausing')).not.toBeNull();
    const pending = findButton('暂停中…');
    expect(pending).not.toBeNull();
    expect(pending?.disabled).toBe(true);
    second.unmount();
  });

});
