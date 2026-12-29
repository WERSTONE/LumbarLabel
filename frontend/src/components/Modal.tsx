import { useEffect, useId, useRef, type ReactNode } from 'react';
import { createPortal } from 'react-dom';
import { Icon } from './Icons';

interface ModalProps {
  title: string;
  onClose: () => void;
  children: ReactNode;
  width?: number;
  className?: string;
  closeDisabled?: boolean;
  role?: 'dialog' | 'alertdialog';
}

const FOCUSABLE =
  'a[href], button:not([disabled]), input:not([disabled]), textarea:not([disabled]), select:not([disabled]), [tabindex]:not([tabindex="-1"])';

// Track open modals so nested dialogs (e.g. confirm overwrite) only close the top one.
const modalStack: symbol[] = [];
const backdropStack: HTMLElement[] = [];

function syncBackdropInert(): void {
  backdropStack.forEach((element, index) => {
    if (index === backdropStack.length - 1) {
      element.removeAttribute('inert');
    } else {
      element.setAttribute('inert', '');
    }
  });
}

function visibleFocusable(root: HTMLElement | null): HTMLElement[] {
  if (!root) return [];
  return Array.from(root.querySelectorAll<HTMLElement>(FOCUSABLE)).filter(
    (element) => element.getClientRects().length > 0 || element === document.activeElement,
  );
}

export function Modal({
  title,
  onClose,
  children,
  width = 380,
  className = '',
  closeDisabled = false,
  role = 'dialog',
}: ModalProps) {
  const panelRef = useRef<HTMLDivElement>(null);
  const backdropRef = useRef<HTMLDivElement>(null);
  const modalIdRef = useRef<symbol>(Symbol('modal'));
  const titleId = useId();
  const onCloseRef = useRef(onClose);
  const closeDisabledRef = useRef(closeDisabled);
  onCloseRef.current = onClose;
  closeDisabledRef.current = closeDisabled;

  useEffect(() => {
    const previous = document.activeElement instanceof HTMLElement ? document.activeElement : null;
    const shell = document.querySelector<HTMLElement>('.app-shell');
    const hadInert = shell?.hasAttribute('inert') ?? false;
    if (shell) shell.setAttribute('inert', '');
    const modalId = modalIdRef.current;
    modalStack.push(modalId);
    const backdrop = backdropRef.current;
    if (backdrop) {
      backdropStack.push(backdrop);
      syncBackdropInert();
    }

    const frame = window.requestAnimationFrame(() => {
      const panel = panelRef.current;
      if (!panel) return;
      const body = panel.querySelector<HTMLElement>('.modal-body');
      const auto = panel.querySelector<HTMLElement>('[data-autofocus]');
      const autoUsable =
        auto && !(auto instanceof HTMLButtonElement && auto.disabled)
          ? auto
          : null;
      const focusTarget =
        autoUsable ??
        body?.querySelector<HTMLElement>(FOCUSABLE) ??
        visibleFocusable(panel)[0] ??
        panel;
      focusTarget.focus();
    });

    const handleKeyDown = (event: KeyboardEvent) => {
      if (modalStack[modalStack.length - 1] !== modalId) return;
      if (event.isComposing || event.keyCode === 229) return;
      if (event.key === 'Escape') {
        // An open dropdown owns Escape first; its document listener closes the menu.
        if (document.querySelector('.dropdown-menu')) return;
        event.preventDefault();
        event.stopPropagation();
        if (!closeDisabledRef.current) onCloseRef.current();
        return;
      }
      if (event.key !== 'Tab') return;
      const items = visibleFocusable(panelRef.current);
      if (items.length === 0) {
        event.preventDefault();
        panelRef.current?.focus();
        return;
      }
      const first = items[0];
      const last = items[items.length - 1];
      const active = document.activeElement as HTMLElement | null;
      if (event.shiftKey) {
        if (active === first || !panelRef.current?.contains(active)) {
          event.preventDefault();
          last.focus();
        }
      } else if (active === last) {
        event.preventDefault();
        first.focus();
      }
    };

    document.addEventListener('keydown', handleKeyDown, true);
    return () => {
      window.cancelAnimationFrame(frame);
      document.removeEventListener('keydown', handleKeyDown, true);
      const index = modalStack.indexOf(modalId);
      if (index >= 0) modalStack.splice(index, 1);
      if (backdrop) {
        const backdropIndex = backdropStack.indexOf(backdrop);
        if (backdropIndex >= 0) backdropStack.splice(backdropIndex, 1);
        backdrop.removeAttribute('inert');
        syncBackdropInert();
      }
      if (shell && !hadInert) shell.removeAttribute('inert');
      if (previous && previous.isConnected) {
        window.requestAnimationFrame(() => previous.focus());
      }
    };
  }, []);

  return createPortal(
    <div
      ref={backdropRef}
      className="modal-backdrop"
      onMouseDown={(event) => {
        if (event.target === event.currentTarget && !closeDisabled) onClose();
      }}
    >
      <div
        ref={panelRef}
        className={`modal-panel ${className}`}
        style={{ width }}
        role={role}
        aria-modal="true"
        aria-labelledby={titleId}
        tabIndex={-1}
      >
        <header className="modal-header">
          <h2 id={titleId} className="modal-title">
            {title}
          </h2>
          <button
            type="button"
            className="icon-btn modal-close"
            aria-label="关闭"
            title="关闭（Esc）"
            disabled={closeDisabled}
            onClick={onClose}
          >
            <Icon name="x" size={15} />
          </button>
        </header>
        <div className="modal-body">{children}</div>
      </div>
    </div>,
    document.body,
  );
}
