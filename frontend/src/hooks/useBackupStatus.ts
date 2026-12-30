import { useCallback, useEffect, useRef, useState } from 'react';
import { fetchBackupStatus } from '../api/client';
import type { BackupStatusResponse } from '../api/types';

/**
 * Keeps the titlebar backup health badge in sync with the current subject.
 * Failures are silent by design so a missing optional endpoint never disrupts
 * annotation; the backup dialog surfaces detailed errors on demand.
 */
export function useBackupStatus(subject: string | null) {
  const [backupStatus, setBackupStatus] = useState<BackupStatusResponse | null>(null);
  const tokenRef = useRef(0);
  const subjectRef = useRef(subject);
  subjectRef.current = subject;

  const refreshBackupStatus = useCallback(() => {
    const target = subjectRef.current;
    const token = tokenRef.current + 1;
    tokenRef.current = token;
    if (!target) {
      setBackupStatus(null);
      return;
    }
    void fetchBackupStatus(target)
      .then((response) => {
        if (token !== tokenRef.current || subjectRef.current !== target) return;
        setBackupStatus(response);
      })
      .catch(() => {
        if (token !== tokenRef.current || subjectRef.current !== target) return;
        setBackupStatus(null);
      });
  }, []);

  useEffect(() => {
    setBackupStatus(null);
    refreshBackupStatus();
  }, [subject, refreshBackupStatus]);

  const applyBackupStatus = useCallback((response: BackupStatusResponse) => {
    if (subjectRef.current !== response.subject) return;
    tokenRef.current += 1;
    setBackupStatus(response);
  }, []);

  const backupIssueCount =
    subject && backupStatus?.subject === subject
      ? backupStatus.health?.issue_count ?? backupStatus.health?.issues?.length ?? 0
      : 0;

  return { backupStatus, backupIssueCount, refreshBackupStatus, applyBackupStatus };
}
