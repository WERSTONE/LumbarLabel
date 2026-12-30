import { Component, type ErrorInfo, type ReactNode } from 'react';
import { EmptyCard } from './EmptyState';
import { Icon } from './Icons';

interface ErrorBoundaryProps {
  children: ReactNode;
}

interface ErrorBoundaryState {
  hasError: boolean;
}

export class ErrorBoundary extends Component<ErrorBoundaryProps, ErrorBoundaryState> {
  state: ErrorBoundaryState = { hasError: false };

  static getDerivedStateFromError(): ErrorBoundaryState {
    return { hasError: true };
  }

  componentDidCatch(error: Error, info: ErrorInfo): void {
    console.error('LumbarLabel render error', error, info.componentStack);
  }

  private handleReload = (): void => {
    window.location.reload();
  };

  render(): ReactNode {
    if (!this.state.hasError) return this.props.children;
    return (
      <div className="app-shell app-shell-message">
        <div className="message-area">
          <EmptyCard
            icon="alert"
            title="界面遇到异常"
            message="请重新载入以继续使用。"
            actions={
              <button
                type="button"
                className="btn btn-primary"
                onClick={this.handleReload}
              >
                <Icon name="refresh" size={15} />
                重新载入
              </button>
            }
          />
        </div>
      </div>
    );
  }
}
