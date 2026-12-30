import {
  Fragment,
  useCallback,
  useEffect,
  useId,
  useLayoutEffect,
  useRef,
  useState,
  type KeyboardEvent as ReactKeyboardEvent,
  type ReactNode,
} from 'react';
import { createPortal } from 'react-dom';
import { Icon, type IconName } from './Icons';

export interface ActionMenuItem {
  id: string;
  label: string;
  icon?: IconName;
  shortcut?: string;
  meta?: string;
  metaTone?: 'default' | 'alert';
  ariaLabel?: string;
  title?: string;
  disabled?: boolean;
  danger?: boolean;
  separatorBefore?: boolean;
  onSelect: () => void;
}

export interface ActionMenuProps {
  ariaLabel: string;
  items: ActionMenuItem[];
  label?: ReactNode;
  icon?: IconName;
  triggerClassName?: string;
  title?: string;
  badge?: ReactNode;
  align?: 'start' | 'end';
  menuWidth?: number;
  disabled?: boolean;
}

interface MenuPosition {
  left: number;
  top: number;
  width: number;
  maxHeight: number;
  above: boolean;
}

function firstEnabledIndex(items: ActionMenuItem[]): number {
  return items.findIndex((item) => !item.disabled);
}

function lastEnabledIndex(items: ActionMenuItem[]): number {
  for (let index = items.length - 1; index >= 0; index -= 1) {
    if (!items[index]?.disabled) return index;
  }
  return -1;
}

function stepEnabledIndex(
  items: ActionMenuItem[],
  from: number,
  step: 1 | -1,
): number {
  const count = items.length;
  if (count === 0) return -1;
  let index = from;
  for (let visited = 0; visited < count; visited += 1) {
    index = (index + step + count) % count;
    if (!items[index]?.disabled) return index;
  }
  return -1;
}

export function ActionMenu({
  ariaLabel,
  items,
  label,
  icon,
  triggerClassName = '',
  title,
  badge,
  align = 'start',
  menuWidth = 220,
  disabled = false,
}: ActionMenuProps) {
  const [open, setOpen] = useState(false);
  const [activeIndex, setActiveIndex] = useState(-1);
  const [position, setPosition] = useState<MenuPosition>({
    left: 8,
    top: 8,
    width: menuWidth,
    maxHeight: 300,
    above: false,
  });
  const triggerRef = useRef<HTMLButtonElement>(null);
  const menuRef = useRef<HTMLDivElement>(null);
  const itemsRef = useRef(items);
  itemsRef.current = items;
  const generatedId = useId().replace(/[^a-zA-Z0-9_-]/g, '');
  const menuId = `action-menu-${generatedId}`;
  const inactive = disabled || items.length === 0;

  const updatePosition = useCallback(() => {
    const trigger = triggerRef.current;
    if (!trigger) return;
    const rect = trigger.getBoundingClientRect();
    const currentItems = itemsRef.current;
    const estimatedHeight =
      currentItems.reduce(
        (sum, item) => sum + 30 + (item.separatorBefore ? 9 : 0),
        0,
      ) + 12;
    const menu = menuRef.current;
    const measured = menu ? menu.scrollHeight : 0;
    const desiredHeight = measured > 0 ? measured : estimatedHeight;
    const viewportWidth = window.innerWidth || 0;
    const viewportHeight = window.innerHeight || 0;
    const margin = 8;
    const gap = 4;
    const width = Math.max(menuWidth, Math.ceil(rect.width));
    const spaceBelow = viewportHeight - rect.bottom - margin;
    const spaceAbove = rect.top - margin;
    const above = desiredHeight > spaceBelow && spaceAbove > spaceBelow;
    const maxHeight = Math.max(
      60,
      Math.min(340, above ? spaceAbove - gap : spaceBelow - gap),
    );
    const clampedHeight = Math.min(desiredHeight, maxHeight);
    const rawLeft = align === 'end' ? rect.right - width : rect.left;
    const left = Math.min(
      Math.max(margin, rawLeft),
      Math.max(margin, viewportWidth - width - margin),
    );
    const top = above
      ? Math.max(margin, rect.top - clampedHeight - gap)
      : Math.max(
          margin,
          Math.min(
            rect.bottom + gap,
            Math.max(margin, viewportHeight - clampedHeight - margin),
          ),
        );
    setPosition({ left, top, width, maxHeight, above });
  }, [align, menuWidth]);

  const closeMenu = useCallback((restoreFocus = false) => {
    setOpen(false);
    if (restoreFocus) triggerRef.current?.focus();
  }, []);

  const focusItem = useCallback((index: number) => {
    const node = menuRef.current?.querySelector<HTMLElement>(
      `[data-action-index="${index}"]`,
    );
    if (!node) return;
    node.focus();
    node.scrollIntoView?.({ block: 'nearest' });
  }, []);

  const openMenu = useCallback(
    (edge: 'first' | 'last' = 'first') => {
      if (disabled || itemsRef.current.length === 0) return;
      const index =
        edge === 'last'
          ? lastEnabledIndex(itemsRef.current)
          : firstEnabledIndex(itemsRef.current);
      setActiveIndex(index);
      setOpen(true);
    },
    [disabled],
  );

  const activate = useCallback(
    (index: number) => {
      const item = itemsRef.current[index];
      if (!item || item.disabled) return;
      closeMenu(true);
      item.onSelect();
    },
    [closeMenu],
  );

  const moveActive = useCallback(
    (step: 1 | -1) => {
      const current = activeIndex;
      const next = stepEnabledIndex(itemsRef.current, current, step);
      if (next < 0) return;
      setActiveIndex(next);
      focusItem(next);
    },
    [activeIndex, focusItem],
  );

  const moveEdge = useCallback(
    (edge: 'first' | 'last') => {
      const next =
        edge === 'first'
          ? firstEnabledIndex(itemsRef.current)
          : lastEnabledIndex(itemsRef.current);
      if (next < 0) return;
      setActiveIndex(next);
      focusItem(next);
    },
    [focusItem],
  );

  useLayoutEffect(() => {
    if (!open) return;
    updatePosition();
  }, [open, updatePosition]);

  useEffect(() => {
    if (!open) return;
    const current = itemsRef.current;
    const index = activeIndex >= 0 ? activeIndex : firstEnabledIndex(current);
    const node =
      index >= 0
        ? menuRef.current?.querySelector<HTMLElement>(
            `[data-action-index="${index}"]`,
          )
        : null;
    if (node) {
      node.focus();
      node.scrollIntoView?.({ block: 'nearest' });
    } else {
      menuRef.current?.focus();
    }
    // Focus only on open; pointer hover later updates activeIndex without stealing focus.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [open]);

  useEffect(() => {
    if (!open) return;
    const onKeyDown = (event: KeyboardEvent) => {
      if (event.key !== 'Escape' || event.isComposing || event.keyCode === 229) {
        return;
      }
      event.preventDefault();
      event.stopPropagation();
      closeMenu(true);
    };
    document.addEventListener('keydown', onKeyDown, true);
    return () => document.removeEventListener('keydown', onKeyDown, true);
  }, [open, closeMenu]);

  useEffect(() => {
    if (!open) return;
    const onPointerDown = (event: PointerEvent) => {
      const target = event.target as Node | null;
      if (
        target &&
        (triggerRef.current?.contains(target) || menuRef.current?.contains(target))
      ) {
        return;
      }
      closeMenu(false);
    };
    const onResize = () => updatePosition();
    const onScroll = (event: Event) => {
      const target = event.target as Node | null;
      if (target && menuRef.current?.contains(target)) return;
      updatePosition();
    };
    document.addEventListener('pointerdown', onPointerDown, true);
    window.addEventListener('resize', onResize);
    window.addEventListener('scroll', onScroll, true);
    return () => {
      document.removeEventListener('pointerdown', onPointerDown, true);
      window.removeEventListener('resize', onResize);
      window.removeEventListener('scroll', onScroll, true);
    };
  }, [open, closeMenu, updatePosition]);

  const handleTriggerKeyDown = (
    event: ReactKeyboardEvent<HTMLButtonElement>,
  ) => {
    if (inactive) return;
    if (event.nativeEvent.isComposing || event.keyCode === 229) return;
    const { key } = event;
    if (!open) {
      if (key === 'ArrowDown' || key === 'Enter' || key === ' ') {
        event.preventDefault();
        openMenu('first');
      } else if (key === 'ArrowUp') {
        event.preventDefault();
        openMenu('last');
      } else if (key === 'Home') {
        event.preventDefault();
        openMenu('first');
      } else if (key === 'End') {
        event.preventDefault();
        openMenu('last');
      }
      return;
    }
    if (key === 'ArrowDown') {
      event.preventDefault();
      moveActive(1);
    } else if (key === 'ArrowUp') {
      event.preventDefault();
      moveActive(-1);
    } else if (key === 'Home') {
      event.preventDefault();
      moveEdge('first');
    } else if (key === 'End') {
      event.preventDefault();
      moveEdge('last');
    } else if (key === 'Enter' || key === ' ') {
      event.preventDefault();
      activate(activeIndex);
    } else if (key === 'Escape') {
      event.preventDefault();
      event.stopPropagation();
      closeMenu(true);
    } else if (key === 'Tab') {
      event.preventDefault();
      closeMenu(true);
    }
  };

  const handleMenuKeyDown = (event: ReactKeyboardEvent<HTMLDivElement>) => {
    if (event.nativeEvent.isComposing || event.keyCode === 229) return;
    const { key } = event;
    if (key === 'ArrowDown') {
      event.preventDefault();
      moveActive(1);
    } else if (key === 'ArrowUp') {
      event.preventDefault();
      moveActive(-1);
    } else if (key === 'Home') {
      event.preventDefault();
      moveEdge('first');
    } else if (key === 'End') {
      event.preventDefault();
      moveEdge('last');
    } else if (key === 'Enter' || key === ' ') {
      event.preventDefault();
      activate(activeIndex);
    } else if (key === 'Escape') {
      event.preventDefault();
      event.stopPropagation();
      closeMenu(true);
    } else if (key === 'Tab') {
      event.preventDefault();
      event.stopPropagation();
      closeMenu(true);
    }
  };

  return (
    <>
      <button
        ref={triggerRef}
        type="button"
        className={`action-menu-trigger ${triggerClassName}`.trim()}
        aria-label={ariaLabel}
        aria-haspopup="menu"
        aria-expanded={open}
        aria-controls={menuId}
        disabled={inactive}
        title={title}
        data-no-drag
        onClick={() => {
          if (open) closeMenu(true);
          else openMenu('first');
        }}
        onKeyDown={handleTriggerKeyDown}
      >
        {icon ? <Icon name={icon} size={15} /> : null}
        {label != null ? (
          <span className="action-menu-trigger-label">{label}</span>
        ) : null}
        {badge}
        <Icon
          name="chevronDown"
          size={12}
          className="action-menu-trigger-chevron"
        />
      </button>
      {open
        ? createPortal(
            <div
              ref={menuRef}
              id={menuId}
              role="menu"
              aria-label={ariaLabel}
              className="action-menu"
              tabIndex={-1}
              data-placement={position.above ? 'above' : 'below'}
              style={{
                left: position.left,
                top: position.top,
                width: position.width,
                maxHeight: position.maxHeight,
                transformOrigin: position.above
                  ? 'bottom center'
                  : 'top center',
              }}
              onKeyDown={handleMenuKeyDown}
            >
              {items.map((item, index) => (
                <Fragment key={item.id}>
                  {item.separatorBefore ? (
                    <div
                      className="action-menu-separator"
                      role="separator"
                    />
                  ) : null}
                  <button
                    type="button"
                    role="menuitem"
                    className={`action-menu-item ${
                      index === activeIndex ? 'is-active' : ''
                    } ${item.danger ? 'is-danger' : ''}`}
                    data-action-index={index}
                    aria-label={item.ariaLabel}
                    title={item.title ?? item.label}
                    disabled={item.disabled}
                    aria-disabled={item.disabled || undefined}
                    tabIndex={-1}
                    onPointerDown={(event) => event.preventDefault()}
                    onPointerMove={() => {
                      if (!item.disabled && index !== activeIndex) {
                        setActiveIndex(index);
                      }
                    }}
                    onClick={() => activate(index)}
                  >
                    <span className="action-menu-item-icon" aria-hidden="true">
                      {item.icon ? <Icon name={item.icon} size={14} /> : null}
                    </span>
                    <span className="action-menu-item-label">{item.label}</span>
                    {item.meta ? (
                      <span
                        className={`action-menu-item-meta ${
                          item.metaTone === 'alert' ? 'is-alert' : ''
                        }`}
                      >
                        {item.meta}
                      </span>
                    ) : null}
                    {item.shortcut ? (
                      <span className="action-menu-item-shortcut">
                        {item.shortcut}
                      </span>
                    ) : null}
                  </button>
                </Fragment>
              ))}
            </div>,
            document.body,
          )
        : null}
    </>
  );
}
