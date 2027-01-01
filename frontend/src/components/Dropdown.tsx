import {
  useCallback,
  useEffect,
  useId,
  useLayoutEffect,
  useRef,
  useState,
  type KeyboardEvent as ReactKeyboardEvent,
} from 'react';
import { createPortal } from 'react-dom';
import { Icon, type IconName } from './Icons';

export interface DropdownOption {
  value: string;
  label: string;
  hint?: string;
  disabled?: boolean;
  dotColor?: string;
}

export interface DropdownProps {
  value: string;
  options: DropdownOption[];
  onChange: (value: string) => void;
  ariaLabel: string;
  className?: string;
  disabled?: boolean;
  title?: string;
  placeholder?: string;
  size?: 'sm' | 'md';
  dataAutofocus?: boolean;
  id?: string;
  leadingIcon?: IconName;
}

interface MenuPosition {
  left: number;
  top: number;
  width: number;
  maxHeight: number;
  above: boolean;
}

export function Dropdown({
  value,
  options,
  onChange,
  ariaLabel,
  className = '',
  disabled = false,
  title,
  placeholder = '请选择',
  size = 'md',
  dataAutofocus = false,
  id,
  leadingIcon,
}: DropdownProps) {
  const [open, setOpen] = useState(false);
  const selectedIndex = Math.max(
    0,
    options.findIndex((option) => option.value === value),
  );
  const [activeIndex, setActiveIndex] = useState(selectedIndex);
  const triggerRef = useRef<HTMLButtonElement>(null);
  const listRef = useRef<HTMLUListElement>(null);
  const typeaheadRef = useRef({ text: '', at: 0 });
  const generatedId = useId();
  const listId = `${id ?? generatedId}-listbox`;
  const [position, setPosition] = useState<MenuPosition>({
    left: 0,
    top: 0,
    width: 0,
    maxHeight: 260,
    above: false,
  });

  const selected = options.find((option) => option.value === value);

  const updatePosition = useCallback(() => {
    const trigger = triggerRef.current;
    if (!trigger) return;
    const rect = trigger.getBoundingClientRect();
    const hasHints = options.some((option) => Boolean(option.hint));
    const listHeight = Math.min(
      Math.max(options.length * (hasHints ? 43 : 30) + 10, 40),
      Math.min(280, window.innerHeight - 24),
    );
    const spaceBelow = window.innerHeight - rect.bottom - 10;
    const above = spaceBelow < listHeight && rect.top > listHeight + 10;
    const width = Math.max(rect.width, 156);
    const left = Math.min(Math.max(8, rect.left), Math.max(8, window.innerWidth - width - 8));
    const top = above ? Math.max(8, rect.top - listHeight - 4) : rect.bottom + 4;
    setPosition({
      left,
      top,
      width,
      maxHeight: Math.min(280, above ? rect.top - 12 : window.innerHeight - top - 8),
      above,
    });
  }, [options.length]);

  const openMenu = useCallback(() => {
    if (disabled) return;
    setActiveIndex(selectedIndex);
    setOpen(true);
  }, [disabled, selectedIndex]);

  const closeMenu = useCallback((restoreFocus = false) => {
    setOpen(false);
    if (restoreFocus) triggerRef.current?.focus();
  }, []);

  const commit = useCallback(
    (index: number) => {
      const option = options[index];
      if (!option || option.disabled) return;
      onChange(option.value);
      closeMenu(true);
    },
    [closeMenu, onChange, options],
  );

  useLayoutEffect(() => {
    if (!open) return;
    updatePosition();
  }, [open, updatePosition]);

  useEffect(() => {
    if (!open) return;
    const onKeyDown = (event: KeyboardEvent) => {
      if (event.key !== 'Escape' || event.isComposing || event.keyCode === 229) return;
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
        (triggerRef.current?.contains(target) || listRef.current?.contains(target))
      ) {
        return;
      }
      closeMenu(false);
    };
    const onViewportChange = () => updatePosition();
    document.addEventListener('pointerdown', onPointerDown, true);
    window.addEventListener('resize', onViewportChange);
    window.addEventListener('scroll', onViewportChange, true);
    return () => {
      document.removeEventListener('pointerdown', onPointerDown, true);
      window.removeEventListener('resize', onViewportChange);
      window.removeEventListener('scroll', onViewportChange, true);
    };
  }, [open, closeMenu, updatePosition]);

  useEffect(() => {
    if (!open) return;
    const node = listRef.current?.querySelector<HTMLElement>(
      `[data-index="${activeIndex}"]`,
    );
    node?.scrollIntoView({ block: 'nearest' });
  }, [activeIndex, open]);

  const moveActive = (delta: number) => {
    if (options.length === 0) return;
    let index = activeIndex;
    for (let step = 0; step < options.length; step += 1) {
      index = (index + delta + options.length) % options.length;
      if (!options[index]?.disabled) {
        setActiveIndex(index);
        return;
      }
    }
  };

  const handleTriggerKeyDown = (event: ReactKeyboardEvent<HTMLButtonElement>) => {
    if (disabled) return;
    if (event.nativeEvent.isComposing || event.keyCode === 229) return;
    const { key } = event;
    if (!open) {
      if (key === 'ArrowDown' || key === 'ArrowUp') {
        event.preventDefault();
        openMenu();
        setActiveIndex(key === 'ArrowDown' ? selectedIndex : options.length - 1);
      } else if (key === 'Home' || key === 'End') {
        event.preventDefault();
        openMenu();
        setActiveIndex(key === 'Home' ? 0 : options.length - 1);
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
      setActiveIndex(0);
    } else if (key === 'End') {
      event.preventDefault();
      setActiveIndex(options.length - 1);
    } else if (key === 'Enter' || key === ' ') {
      event.preventDefault();
      commit(activeIndex);
    } else if (key === 'Escape') {
      event.preventDefault();
      event.stopPropagation();
      closeMenu(true);
    } else if (key === 'Tab') {
      closeMenu(false);
    } else if (key.length === 1) {
      event.preventDefault();
      event.stopPropagation();
      const now = Date.now();
      const buffer =
        now - typeaheadRef.current.at < 600 ? typeaheadRef.current.text + key.toLowerCase() : key.toLowerCase();
      typeaheadRef.current = { text: buffer, at: now };
      const match = options.findIndex(
        (option) => !option.disabled && option.label.toLowerCase().startsWith(buffer),
      );
      if (match >= 0) setActiveIndex(match);
    }
  };

  return (
    <div className={`dropdown ${size === 'sm' ? 'dropdown-sm' : ''} ${className}`}>
      <button
        ref={triggerRef}
        id={id}
        type="button"
        className="dropdown-trigger"
        role="combobox"
        aria-label={ariaLabel}
        aria-haspopup="listbox"
        aria-expanded={open}
        aria-controls={listId}
        aria-activedescendant={open ? `${listId}-${activeIndex}` : undefined}
        disabled={disabled}
        title={title}
        data-autofocus={dataAutofocus ? '' : undefined}
        onClick={() => {
          if (open) closeMenu(false);
          else openMenu();
        }}
        onKeyDown={handleTriggerKeyDown}
      >
        {leadingIcon ? (
          <Icon name={leadingIcon} size={14} className="dropdown-leading-icon" />
        ) : null}
        <span className={`dropdown-value ${selected ? '' : 'is-placeholder'}`}>
          {selected?.dotColor ? (
            <span
              className="dropdown-dot"
              style={{ backgroundColor: selected.dotColor }}
              aria-hidden="true"
            />
          ) : null}
          <span className="dropdown-value-text">{selected?.label ?? placeholder}</span>
        </span>
        <Icon name="chevronDown" size={14} className="dropdown-chevron" />
      </button>
      {open
        ? createPortal(
            <ul
              ref={listRef}
              id={listId}
              role="listbox"
              aria-label={ariaLabel}
              className="dropdown-menu"
              style={{
                left: position.left,
                top: position.top,
                width: position.width,
                maxHeight: position.maxHeight,
                transformOrigin: position.above ? 'bottom center' : 'top center',
              }}
            >
              {options.map((option, index) => (
                <li
                  key={option.value}
                  id={`${listId}-${index}`}
                  role="option"
                  aria-selected={option.value === value}
                  aria-disabled={option.disabled || undefined}
                  data-index={index}
                  className={`dropdown-option ${option.hint ? 'has-hint' : ''} ${
                    index === activeIndex ? 'is-active' : ''
                  } ${option.value === value ? 'is-selected' : ''} ${
                    option.disabled ? 'is-disabled' : ''
                  }`}
                  onPointerDown={(event) => {
                    event.preventDefault();
                    event.stopPropagation();
                  }}
                  onPointerMove={() => {
                    if (!option.disabled) setActiveIndex(index);
                  }}
                  onClick={() => commit(index)}
                >
                  <span className="dropdown-option-check" aria-hidden="true">
                    {option.value === value ? <Icon name="check" size={13} /> : null}
                  </span>
                  {option.dotColor ? (
                    <span
                      className="dropdown-dot"
                      style={{ backgroundColor: option.dotColor }}
                      aria-hidden="true"
                    />
                  ) : null}
                  <span className="dropdown-option-text">
                    <span className="dropdown-option-label">{option.label}</span>
                    {option.hint ? (
                      <span className="dropdown-option-hint">{option.hint}</span>
                    ) : null}
                  </span>
                </li>
              ))}
            </ul>,
            document.body,
          )
        : null}
    </div>
  );
}
