import { afterEach, describe, expect, it, vi } from 'vitest';
import { CommandPalette, type CommandAction } from '../components/CommandPalette';
import { click, pressKey, render, setInputValue } from './test_utils';

function makeActions(overrides?: Partial<CommandAction>[]): CommandAction[] {
  const base: CommandAction[] = [
    {
      id: 'open-settings',
      group: '导航',
      label: '打开设置',
      hint: '模型与数据目录',
      keywords: 'settings config',
      run: vi.fn(),
    },
    {
      id: 'goto-frame',
      group: '导航',
      label: '跳转到帧',
      hint: '输入帧号',
      keywords: 'frame 帧号',
      run: vi.fn(),
    },
    {
      id: 'mark-missing',
      group: '标注',
      label: '标记缺失',
      hint: '椎体 L3',
      keywords: 'missing 缺失 椎体',
      run: vi.fn(),
    },
    {
      id: 'export-data',
      group: '导出',
      label: '导出数据',
      hint: 'CSV',
      keywords: 'export',
      run: vi.fn(),
    },
  ];
  if (!overrides) return base;
  return base.map((action, index) => ({ ...action, ...overrides[index] }));
}

function options(): HTMLButtonElement[] {
  return Array.from(document.querySelectorAll<HTMLButtonElement>('[role="option"]'));
}

function searchInput(): HTMLInputElement {
  const input = document.querySelector<HTMLInputElement>('input[aria-label="搜索命令"]');
  if (!input) throw new Error('search input not found');
  return input;
}

afterEach(() => {
  document.body.innerHTML = '';
});

describe('CommandPalette', () => {
  it('filters by Chinese keywords and multi-token AND queries, and shows an empty state', () => {
    const actions = makeActions();
    const { unmount } = render(
      <CommandPalette actions={actions} onClose={vi.fn()} />,
    );
    expect(options()).toHaveLength(4);
    expect(
      document.querySelector('[role="listbox"]')?.getAttribute('aria-label'),
    ).toBe('命令列表');
    const input = searchInput();
    expect(input.getAttribute('role')).toBe('combobox');
    expect(input.getAttribute('aria-expanded')).toBe('true');

    setInputValue(input, '缺失');
    expect(options()).toHaveLength(1);
    expect(options()[0].textContent).toContain('标记缺失');

    setInputValue(input, '导航 设置');
    expect(options()).toHaveLength(1);
    expect(options()[0].textContent).toContain('打开设置');

    setInputValue(input, '不存在的命令');
    expect(options()).toHaveLength(0);
    expect(document.body.textContent).toContain('没有匹配的命令');
    expect(input.getAttribute('aria-activedescendant')).toBeNull();
    unmount();
  });

  it('cycles active option with arrow keys, supports Home/End, and executes with Enter', () => {
    const calls: string[] = [];
    const onClose = vi.fn(() => calls.push('close'));
    const actions = makeActions();
    actions[1].run = () => calls.push('run');
    const { unmount } = render(
      <CommandPalette actions={actions} onClose={onClose} />,
    );
    const input = searchInput();
    expect(options()[0].getAttribute('aria-selected')).toBe('true');
    expect(options()[1].getAttribute('aria-selected')).toBe('false');

    pressKey('ArrowDown', input);
    expect(options()[1].getAttribute('aria-selected')).toBe('true');
    expect(input.getAttribute('aria-activedescendant')).toBe(options()[1].id);

    pressKey('ArrowUp', input);
    pressKey('ArrowUp', input);
    expect(options()[options().length - 1].getAttribute('aria-selected')).toBe('true');

    pressKey('Home', input);
    expect(options()[0].getAttribute('aria-selected')).toBe('true');
    pressKey('End', input);
    expect(options()[options().length - 1].getAttribute('aria-selected')).toBe('true');

    pressKey('Home', input);
    pressKey('ArrowDown', input);
    pressKey('Enter', input);
    expect(onClose).toHaveBeenCalledTimes(1);
    expect(calls).toEqual(['close', 'run']);
    unmount();
  });

  it('executes an option on click and closes', () => {
    const calls: string[] = [];
    const onClose = vi.fn(() => calls.push('close'));
    const actions = makeActions();
    actions[2].run = () => calls.push('mark');
    const { unmount } = render(
      <CommandPalette actions={actions} onClose={onClose} />,
    );
    click(options()[2]);
    expect(onClose).toHaveBeenCalledTimes(1);
    expect(calls).toEqual(['close', 'mark']);
    unmount();
  });

  it('dismisses through the Modal on Escape', () => {
    const onClose = vi.fn();
    const { unmount } = render(
      <CommandPalette actions={makeActions()} onClose={onClose} />,
    );
    pressKey('Escape', searchInput());
    expect(onClose).toHaveBeenCalledTimes(1);
    unmount();
  });
});
