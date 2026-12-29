import { useCallback, useEffect, useState } from 'react';
import { safeErrorMessage, scanDataRoot } from '../api/client';
import { scanResultIssue, type RootScanState } from '../dataRootOnboarding';

interface UseDataRootScanOptions {
  enabled?: boolean;
  /** Also scan when the root is empty (the API falls back to its configured root). */
  scanEmpty?: boolean;
}

export function useDataRootScan(
  root: string | null | undefined,
  options: UseDataRootScanOptions = {},
) {
  const { enabled = true, scanEmpty = false } = options;
  const [scanState, setScanState] = useState<RootScanState>({ status: 'idle' });
  const [nonce, setNonce] = useState(0);
  const retryScan = useCallback(() => setNonce((value) => value + 1), []);

  useEffect(() => {
    const trimmed = root?.trim() ?? '';
    if (!enabled || (!trimmed && !scanEmpty)) {
      setScanState({ status: 'idle' });
      return;
    }
    let cancelled = false;
    setScanState({ status: 'loading' });
    void scanDataRoot(trimmed || undefined)
      .then((scan) => {
        if (cancelled) return;
        const issue = scanResultIssue(scan);
        if (issue) {
          setScanState({ status: 'error', error: issue, scan });
          return;
        }
        setScanState({ status: 'ready', scan });
      })
      .catch((error: unknown) => {
        if (cancelled) return;
        setScanState({ status: 'error', error: safeErrorMessage(error) });
      });
    return () => {
      cancelled = true;
    };
  }, [root, enabled, scanEmpty, nonce]);

  return { scanState, retryScan };
}
