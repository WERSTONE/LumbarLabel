import { useEffect, type Dispatch, type RefObject, type SetStateAction } from 'react';
import { clamp, normalizeDeg } from '../geometry';
import { VERTEBRAE } from '../api/types';
import type { CanvasHandle } from '../components/Canvas';
import type { SidebarHandle } from '../components/Sidebar';
import type { DialogState } from '../dialogs';
import type { AppState } from './useAppState';

interface UseAppShortcutsOptions {
  stateRef: { current: AppState };
  dialogRef: { current: DialogState };
  sidebarRef: RefObject<SidebarHandle | null>;
  canvasRef: RefObject<CanvasHandle | null>;
  setDialog: Dispatch<SetStateAction<DialogState>>;
  requestDelete: () => void;
  requestMissing: () => void;
  requestConfirmCurrent: (advance?: boolean) => void;
  requestFlip: () => void;
}

function isTypingTarget(target: EventTarget | null): boolean {
  if (!(target instanceof HTMLElement)) return false;
  const tag = target.tagName;
  return (
    tag === 'INPUT' ||
    tag === 'TEXTAREA' ||
    tag === 'SELECT' ||
    target.isContentEditable ||
    target.closest('[contenteditable="true"]') !== null
  );
}

function isInteractiveTarget(target: EventTarget | null): boolean {
  if (!(target instanceof HTMLElement)) return false;
  return Boolean(target.closest('button, a, input, textarea, select, [role="combobox"], [role="button"]'));
}

function isComboboxOrListboxTarget(target: EventTarget | null): boolean {
  if (!(target instanceof HTMLElement)) return false;
  if (target.closest('[role="listbox"], [role="option"], .dropdown-menu')) return true;
  const combobox = target.closest('[role="combobox"]');
  return Boolean(combobox && combobox.getAttribute('aria-expanded') === 'true');
}

export function useAppShortcuts({
  stateRef,
  dialogRef,
  sidebarRef,
  canvasRef,
  setDialog,
  requestDelete,
  requestMissing,
  requestConfirmCurrent,
  requestFlip,
}: UseAppShortcutsOptions): void {
  // Global keyboard shortcuts. Dialogs handle their own Escape/Tab.
  useEffect(() => {
    const handler = (event: KeyboardEvent) => {
      if (event.defaultPrevented) return;
      if (event.isComposing || event.keyCode === 229) return;
      const s = stateRef.current;
      const key = event.key;
      const lower = key.toLowerCase();
      const ctrl = event.ctrlKey || event.metaKey;
      const shift = event.shiftKey;

      if (key === 'F1') {
        event.preventDefault();
        if (dialogRef.current) {
          if (dialogRef.current.type === 'shortcuts') setDialog(null);
          return;
        }
        setDialog({ type: 'shortcuts' });
        return;
      }
      if (dialogRef.current) return;
      if (ctrl && !event.altKey && lower === 'k') {
        event.preventDefault();
        setDialog({ type: 'command' });
        return;
      }
      if (isComboboxOrListboxTarget(event.target)) return;
      if (key === 'F5') {
        event.preventDefault();
        void s.reloadFrame();
        return;
      }
      if (ctrl && !event.altKey) {
        if (lower === 'f') {
          event.preventDefault();
          sidebarRef.current?.focusSearch();
          return;
        }
        if (key === ',') {
          event.preventDefault();
          setDialog({ type: 'settings' });
          return;
        }
        if (lower === 's') {
          event.preventDefault();
          if (!s.busy && s.candidate) void s.saveDraft();
          return;
        }
        if (key === '0') {
          event.preventDefault();
          canvasRef.current?.fit();
          return;
        }
        if (key === '1') {
          event.preventDefault();
          canvasRef.current?.actualSize();
          return;
        }
        if (lower === 'z') {
          if (shift) {
            if (!isTypingTarget(event.target)) {
              event.preventDefault();
              void s.redo();
            }
            return;
          }
          if (s.templateDraft && s.templateDraft.stage === 'contour') {
            event.preventDefault();
            s.popDraftPoint();
            return;
          }
          if (!isTypingTarget(event.target)) {
            event.preventDefault();
            void s.undo();
          }
          return;
        }
        if (lower === 'y') {
          if (!isTypingTarget(event.target)) {
            event.preventDefault();
            void s.redo();
          }
          return;
        }
        return;
      }
      if (event.altKey) return;

      if (isTypingTarget(event.target)) return;
      if (
        (key === 'Enter' || key === ' ') &&
        isInteractiveTarget(event.target) &&
        !(s.candidate && key === 'Enter' && !isInteractiveTarget(event.target))
      ) {
        // Let focused buttons/comboboxes handle Enter/Space themselves.
        return;
      }

      if (key === 'Escape') {
        if (s.templateDraft) {
          event.preventDefault();
          if (s.templateDraft.stage === 'ready') s.rewindDraftToEndplate();
          else s.cancelTemplateDraft(true);
          return;
        }
        if (s.candidate) {
          event.preventDefault();
          s.cancelCandidate(true);
        }
        return;
      }

      if (lower >= '1' && lower <= '6' && lower.length === 1) {
        event.preventDefault();
        s.selectVertebra(VERTEBRAE[Number(lower) - 1]);
        return;
      }
      if (lower === 'h') {
        event.preventDefault();
        s.toggleOverlay();
        return;
      }
      if (lower === 'i') {
        event.preventDefault();
        s.toggleInvert();
        return;
      }
      if (lower === 'g') {
        event.preventDefault();
        s.toggleCrosshair();
        return;
      }
      if (lower === 'o') {
        event.preventDefault();
        s.toggleOnionSkin();
        return;
      }
      if (lower === 'm') {
        event.preventDefault();
        requestMissing();
        return;
      }

      const draft = s.templateDraft;
      if (draft) {
        if (key === 'Enter') {
          event.preventDefault();
          if (draft.stage === 'contour') s.closeDraftContour();
          else if (draft.stage === 'ready') void s.saveTemplateDraft();
          return;
        }
        if (key === 'Backspace') {
          event.preventDefault();
          if (draft.stage === 'contour') s.popDraftPoint();
          return;
        }
        if (lower === 'f') {
          event.preventDefault();
          s.flipAction();
          return;
        }
        if (key === 'Tab' || lower === 'x') {
          event.preventDefault();
          s.toggleDraftArcLong();
          return;
        }
        return;
      }

      const cand = s.candidate;
      if (cand) {
        if (lower === 'a' && s.guidance) {
          event.preventDefault();
          s.applyGuidance();
          return;
        }
        const step = shift ? 10 : 1;
        const t = { ...cand.transform };
        if (key === 'ArrowLeft') {
          event.preventDefault();
          t.cx -= step;
          s.updateCandidateTransform(t);
          return;
        }
        if (key === 'ArrowRight') {
          event.preventDefault();
          t.cx += step;
          s.updateCandidateTransform(t);
          return;
        }
        if (key === 'ArrowUp') {
          event.preventDefault();
          t.cy -= step;
          s.updateCandidateTransform(t);
          return;
        }
        if (key === 'ArrowDown') {
          event.preventDefault();
          t.cy += step;
          s.updateCandidateTransform(t);
          return;
        }
        if (key === 'Enter') {
          event.preventDefault();
          requestConfirmCurrent(shift);
          return;
        }
        if (lower === 'f') {
          event.preventDefault();
          requestFlip();
          return;
        }
        if (key === '[' || key === '-' || key === '_') {
          event.preventDefault();
          t.lam = clamp(t.lam * 0.99, 0.15, 8);
          s.updateCandidateTransform(t);
          return;
        }
        if (key === ']' || key === '=' || key === '+') {
          event.preventDefault();
          t.lam = clamp(t.lam * 1.01, 0.15, 8);
          s.updateCandidateTransform(t);
          return;
        }
        if (key === ',') {
          event.preventDefault();
          t.phi_deg = normalizeDeg(t.phi_deg - 1);
          s.updateCandidateTransform(t);
          return;
        }
        if (key === '.') {
          event.preventDefault();
          t.phi_deg = normalizeDeg(t.phi_deg + 1);
          s.updateCandidateTransform(t);
          return;
        }
        if (lower === 'r') {
          event.preventDefault();
          t.phi_deg = normalizeDeg(t.phi_deg + (shift ? -1 : 1));
          s.updateCandidateTransform(t);
          return;
        }
        if (lower === 's') {
          event.preventDefault();
          t.lam = clamp(t.lam * (shift ? 0.99 : 1.01), 0.15, 8);
          s.updateCandidateTransform(t);
          return;
        }
        return;
      }

      if (key === 'ArrowLeft') {
        event.preventDefault();
        s.navigateFrame(-1);
        return;
      }
      if (key === 'ArrowRight') {
        event.preventDefault();
        s.navigateFrame(1);
        return;
      }
      if (key === 'Delete' || key === 'Backspace') {
        event.preventDefault();
        requestDelete();
        return;
      }
      if (lower === 'f') {
        event.preventDefault();
        requestFlip();
        return;
      }
      if (lower === 't') {
        event.preventDefault();
        s.enterPlacement();
        return;
      }
      if (lower === 'e') {
        event.preventDefault();
        s.editSelected();
        return;
      }
    };

    window.addEventListener('keydown', handler);
    return () => window.removeEventListener('keydown', handler);
  }, [requestConfirmCurrent, requestDelete, requestFlip, requestMissing]);
}
