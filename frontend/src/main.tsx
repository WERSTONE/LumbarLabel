import { createRoot } from 'react-dom/client';
import App from './App';
import { initializeApiConfig } from './api/client';
import { ErrorBoundary } from './components/ErrorBoundary';
import './styles.css';

async function start(): Promise<void> {
  // Resolve the Tauri sidecar port/token before the first React render.
  // initializeApiConfig never rejects: it falls back to loopback defaults so
  // the app can render its boot error state if config lookup fails.
  await initializeApiConfig();
  const rootElement = document.getElementById('root');
  if (!rootElement) throw new Error('Missing #root element');
  createRoot(rootElement).render(
    <ErrorBoundary>
      <App />
    </ErrorBoundary>,
  );
}

void start();
