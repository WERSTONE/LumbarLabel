import type { ReactNode } from 'react';
import { Icon, type IconName } from './Icons';

interface EmptyCardProps {
  icon: IconName;
  title: string;
  message: ReactNode;
  hint?: ReactNode;
  actions?: ReactNode;
  loading?: boolean;
}

export function EmptyCard({ icon, title, message, hint, actions, loading }: EmptyCardProps) {
  return (
    <div className="empty-card" role="status">
      <div className="empty-icon" aria-hidden="true">
        {loading ? <span className="spinner" /> : <Icon name={icon} size={26} />}
      </div>
      <h2 className="empty-title">{title}</h2>
      <p className="empty-message">{message}</p>
      {hint ? <div className="empty-hint">{hint}</div> : null}
      {actions ? <div className="empty-actions">{actions}</div> : null}
    </div>
  );
}
