import { useCallback, useEffect, useState } from 'react';
import {
  mergeRecentDataRoot,
  readRecentDataRoots,
  storeRecentDataRoots,
} from '../dataRootOnboarding';
import type { AppPhase } from './appState/helpers';

export function useRecentDataRoots(dataRoot: string | null, phase: AppPhase) {
  const [recentRoots, setRecentRoots] = useState<string[]>(() => readRecentDataRoots());

  const recordRecentRoot = useCallback((root: string) => {
    const trimmed = root.trim();
    if (!trimmed) return;
    setRecentRoots((previous) => {
      const next = mergeRecentDataRoot(previous, trimmed);
      if (next === previous) return previous;
      storeRecentDataRoots(next);
      return next;
    });
  }, []);

  useEffect(() => {
    if (phase === 'booting') return;
    if (!dataRoot || !dataRoot.trim()) return;
    recordRecentRoot(dataRoot);
  }, [dataRoot, phase, recordRecentRoot]);

  return { recentRoots, recordRecentRoot };
}
