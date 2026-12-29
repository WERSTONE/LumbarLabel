import { useCallback, useEffect, useRef, useState } from 'react';
import { safeErrorMessage, scanDataRoot } from '../api/client';
import {
  scanResultIssue,
  type PendingDataRoot,
} from '../dataRootOnboarding';
import { pickDataDirectory } from '../dataDirectory';
import { useDataRootScan } from './useDataRootScan';
import type { ToastTone } from './appState/helpers';

interface UseDataRootOnboardingOptions {
  dataRoot: string | null;
  onChangeDataRoot: (path: string) => Promise<void>;
  onRefresh: () => void | Promise<void>;
  onRecordRecentRoot: (root: string) => void;
  showToast: (message: string, tone?: ToastTone) => void;
}

export function useDataRootOnboarding({
  dataRoot,
  onChangeDataRoot,
  onRefresh,
  onRecordRecentRoot,
  showToast,
}: UseDataRootOnboardingOptions) {
  const { scanState, retryScan } = useDataRootScan(dataRoot, { scanEmpty: true });
  const [pendingRoot, setPendingRoot] = useState<PendingDataRoot | null>(null);
  const [usingPending, setUsingPending] = useState(false);
  const [copied, setCopied] = useState(false);
  const pendingTokenRef = useRef(0);
  const copyTimerRef = useRef<number | null>(null);

  useEffect(
    () => () => {
      pendingTokenRef.current += 1;
      if (copyTimerRef.current !== null) window.clearTimeout(copyTimerRef.current);
    },
    [],
  );

  const scanCandidateRoot = useCallback(async (rawPath: string) => {
    const path = rawPath.trim();
    if (!path) {
      setPendingRoot({ path: rawPath, status: 'invalid', error: '数据目录不能为空，请重新选择。' });
      return;
    }
    const token = pendingTokenRef.current + 1;
    pendingTokenRef.current = token;
    setPendingRoot({ path, status: 'scanning' });
    try {
      const scan = await scanDataRoot(path);
      if (token !== pendingTokenRef.current) return;
      const issue = scanResultIssue(scan);
      if (issue) {
        setPendingRoot({ path, status: 'invalid', error: issue });
        return;
      }
      setPendingRoot({ path, status: 'ready', scan });
    } catch (error) {
      if (token !== pendingTokenRef.current) return;
      setPendingRoot({ path, status: 'invalid', error: safeErrorMessage(error) });
    }
  }, []);

  const chooseDataRoot = useCallback(async (): Promise<boolean> => {
    let selected: string | null = null;
    try {
      selected = await pickDataDirectory(dataRoot);
    } catch (error) {
      showToast(`选择目录失败：${safeErrorMessage(error)}`, 'error');
      return false;
    }
    if (!selected) return false;
    const trimmed = selected.trim();
    if (!trimmed) return false;
    if (trimmed === dataRoot) {
      showToast('当前已是该数据目录', 'info');
      return false;
    }
    await scanCandidateRoot(trimmed);
    return true;
  }, [dataRoot, scanCandidateRoot, showToast]);

  const cancelPendingRoot = useCallback(() => {
    pendingTokenRef.current += 1;
    setPendingRoot(null);
  }, []);

  const usePendingRoot = useCallback(async () => {
    if (!pendingRoot || pendingRoot.status !== 'ready' || usingPending) return;
    const path = pendingRoot.path;
    setUsingPending(true);
    try {
      await onChangeDataRoot(path);
      onRecordRecentRoot(path);
      showToast('已切换数据目录', 'success');
      setPendingRoot(null);
      retryScan();
    } catch (error) {
      const message = safeErrorMessage(error);
      setPendingRoot({
        path,
        status: 'invalid',
        error: `切换失败：${message}`,
      });
      showToast(`切换数据目录失败：${message}`, 'error');
    } finally {
      setUsingPending(false);
    }
  }, [onChangeDataRoot, onRecordRecentRoot, pendingRoot, retryScan, showToast, usingPending]);

  const copyDataRoot = useCallback(async () => {
    const root = dataRoot?.trim();
    if (!root) return;
    try {
      if (navigator.clipboard?.writeText) {
        await navigator.clipboard.writeText(root);
      } else {
        const input = document.createElement('textarea');
        input.value = root;
        input.style.position = 'fixed';
        input.style.opacity = '0';
        document.body.appendChild(input);
        input.select();
        document.execCommand('copy');
        input.remove();
      }
      showToast('已复制数据目录', 'success');
      setCopied(true);
      if (copyTimerRef.current !== null) window.clearTimeout(copyTimerRef.current);
      copyTimerRef.current = window.setTimeout(() => setCopied(false), 1600);
    } catch {
      showToast('复制失败，请手动选择路径', 'error');
    }
  }, [dataRoot, showToast]);

  return {
    scanState,
    retryScan,
    pendingRoot,
    usingPending,
    copied,
    chooseDataRoot,
    scanCandidateRoot,
    cancelPendingRoot,
    usePendingRoot,
    copyDataRoot,
    refresh: onRefresh,
  };
}
