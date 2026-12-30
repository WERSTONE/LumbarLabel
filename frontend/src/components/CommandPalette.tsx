import { useEffect, useId, useMemo, useRef, useState, type KeyboardEvent as ReactKeyboardEvent } from 'react';
import {
  filterCommands,
  groupCommands,
  MAX_VISIBLE_COMMANDS,
} from '../lib/commandPalette';
import { Icon } from './Icons';
import { Modal } from './Modal';

export interface CommandAction {
  id: string;
  group: string;
  label: string;
  hint?: string;
  keywords?: string;
  run: () => void;
}

export function CommandPalette({
  actions,
  onClose,
}: {
  actions: CommandAction[];
  onClose: () => void;
}) {
  const [query, setQuery] = useState('');
  const [activeIndex, setActiveIndex] = useState(0);
  const inputRef = useRef<HTMLInputElement>(null);
  const listRef = useRef<HTMLDivElement>(null);

  const rawId = useId();
  const baseId = `command-${rawId.replace(/[^a-zA-Z0-9_-]/g, '')}`;
  const listboxId = `${baseId}-listbox`;
  const optionId = (index: number) => `${baseId}-option-${index}`;

  const filtered = useMemo(
    () => filterCommands(actions, query).slice(0, MAX_VISIBLE_COMMANDS),
    [actions, query],
  );
  const groups = useMemo(() => groupCommands(filtered), [filtered]);
  const ordered = useMemo(
    () => groups.flatMap((group) => group.items),
    [groups],
  );
  const indexByAction = useMemo(() => {
    const map = new Map<CommandAction, number>();
    ordered.forEach((action, index) => map.set(action, index));
    return map;
  }, [ordered]);

  const active =
    ordered.length === 0
      ? -1
      : Math.max(0, Math.min(activeIndex, ordered.length - 1));

  useEffect(() => {
    if (active < 0) return;
    const list = listRef.current;
    if (!list) return;
    const element = list.querySelector<HTMLElement>(
      `[data-command-index="${active}"]`,
    );
    element?.scrollIntoView?.({ block: 'nearest' });
  }, [active]);

  const moveActive = (delta: number) => {
    if (ordered.length === 0) return;
    const current = active < 0 ? 0 : active;
    const next = (current + delta + ordered.length) % ordered.length;
    setActiveIndex(next);
  };

  const executeAction = (action: CommandAction | undefined) => {
    if (!action) return;
    onClose();
    action.run();
  };

  const handleKeyDown = (event: ReactKeyboardEvent<HTMLInputElement>) => {
    if (event.nativeEvent.isComposing || event.nativeEvent.keyCode === 229) return;
    if (event.ctrlKey || event.metaKey || event.altKey) return;
    switch (event.key) {
      case 'ArrowDown':
        event.preventDefault();
        moveActive(1);
        return;
      case 'ArrowUp':
        event.preventDefault();
        moveActive(-1);
        return;
      case 'Home':
        event.preventDefault();
        if (ordered.length > 0) setActiveIndex(0);
        return;
      case 'End':
        event.preventDefault();
        if (ordered.length > 0) setActiveIndex(ordered.length - 1);
        return;
      case 'Enter':
        event.preventDefault();
        executeAction(ordered[active]);
        return;
      case 'Tab':
        event.preventDefault();
        inputRef.current?.focus();
        return;
      default:
        return;
    }
  };

  return (
    <Modal
      title="命令面板"
      onClose={onClose}
      width={540}
      className="command-palette-modal"
    >
      <div className="command-palette">
        <div className="command-search">
          <span className="command-search-icon" aria-hidden="true">
            <Icon name="search" size={15} />
          </span>
          <input
            ref={inputRef}
            type="text"
            className="command-search-input"
            data-autofocus
            value={query}
            onChange={(event) => {
              setQuery(event.target.value);
              setActiveIndex(0);
            }}
            onKeyDown={handleKeyDown}
            placeholder="搜索命令、帧号、椎体或对象…"
            aria-label="搜索命令"
            role="combobox"
            aria-expanded="true"
            aria-controls={listboxId}
            aria-autocomplete="list"
            aria-activedescendant={active >= 0 ? optionId(active) : undefined}
            spellCheck={false}
            autoComplete="off"
          />
        </div>

        <div
          ref={listRef}
          id={listboxId}
          className="command-list"
          role="listbox"
          aria-label="命令列表"
        >
          {ordered.length === 0 ? (
            <div className="command-empty" role="status">
              没有匹配的命令
            </div>
          ) : (
            groups.map((group) => (
              <div
                key={group.group}
                className="command-group"
                role="group"
                aria-label={group.group}
              >
                <div className="command-group-label" aria-hidden="true">
                  {group.group}
                </div>
                {group.items.map((action) => {
                  const index = indexByAction.get(action) ?? 0;
                  const isActive = index === active;
                  return (
                    <button
                      key={`${action.id}-${index}`}
                      id={optionId(index)}
                      type="button"
                      role="option"
                      aria-selected={isActive}
                      tabIndex={-1}
                      className={`command-option ${isActive ? 'is-active' : ''}`}
                      data-command-index={index}
                      title={
                        action.hint
                          ? `${action.label} · ${action.hint}`
                          : action.label
                      }
                      onMouseEnter={() => setActiveIndex(index)}
                      onMouseDown={(event) => event.preventDefault()}
                      onClick={() => executeAction(action)}
                    >
                      <span className="command-option-main">
                        <span className="command-option-label">{action.label}</span>
                        {action.hint ? (
                          <span className="command-option-hint">{action.hint}</span>
                        ) : null}
                      </span>
                      {isActive ? (
                        <span className="command-option-key" aria-hidden="true">
                          ↵
                        </span>
                      ) : null}
                    </button>
                  );
                })}
              </div>
            ))
          )}
        </div>

        <div className="command-footer" aria-hidden="true">
          <span className="command-footer-item">
            <kbd>↑↓</kbd>选择
          </span>
          <span className="command-footer-item">
            <kbd>Enter</kbd>执行
          </span>
          <span className="command-footer-item">
            <kbd>Esc</kbd>关闭
          </span>
        </div>
      </div>
    </Modal>
  );
}
