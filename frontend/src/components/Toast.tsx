import { useEffect } from 'react';
import { createPortal } from 'react-dom';
import { Icon } from './Icons';

export interface ToastData {
  id: number;
  message: string;
  tone: 'info' | 'success' | 'error';
}

export function Toast({
  toast,
  onDismiss,
}: {
  toast: ToastData | null;
  onDismiss: (id: number) => void;
}) {
  useEffect(() => {
    if (!toast) return;
    const duration = toast.tone === 'error' ? 7000 : 2800;
    const timer = window.setTimeout(() => onDismiss(toast.id), duration);
    return () => window.clearTimeout(timer);
  }, [toast, onDismiss]);

  if (!toast) return null;

  return createPortal(
    <div
      key={toast.id}
      className={`toast toast-${toast.tone}`}
      role={toast.tone === 'error' ? 'alert' : 'status'}
      aria-live={toast.tone === 'error' ? 'assertive' : 'polite'}
    >
      <span className="toast-icon" aria-hidden="true">
        {toast.tone === 'error' ? (
          <Icon name="alert" size={14} />
        ) : toast.tone === 'success' ? (
          <Icon name="check" size={14} />
        ) : (
          <span className="toast-dot" />
        )}
      </span>
      <span className="toast-message">{toast.message}</span>
      <button
        type="button"
        className="toast-close"
        aria-label="关闭提示"
        onClick={() => onDismiss(toast.id)}
      >
        <Icon name="x" size={12} />
      </button>
    </div>,
    document.body,
  );
}
