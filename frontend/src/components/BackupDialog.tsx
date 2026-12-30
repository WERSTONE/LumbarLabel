import { useCallback, useEffect, useRef, useState } from 'react';
import {
  createBackup,
  fetchBackupStatus,
  restoreBackup,
  safeErrorMessage,
} from '../api/client';
import type { BackupInfo, BackupStatusResponse } from '../api/types';
import {
  backupIssueKindLabel,
  formatBackupSize,
  formatBackupTime,
  formatLastBackupLabel,
} from '../lib/backup';
import { Icon } from './Icons';
import { Modal } from './Modal';

interface BackupDialogProps {
  subject: string;
  onClose: () => void;
  onRestored: () => void;
  onNotify?: (message: string, tone: 'info' | 'success' | 'error') => void;
  onStatusChange?: (status: BackupStatusResponse) => void;
}

export function BackupDialog({
  subject,
  onClose,
  onRestored,
  onNotify,
  onStatusChange,
}: BackupDialogProps) {
  const [status, setStatus] = useState<BackupStatusResponse | null>(null);
  const [loading, setLoading] = useState(true);
  const [loadError, setLoadError] = useState<string | null>(null);
  const [creating, setCreating] = useState(false);
  const [restoring, setRestoring] = useState(false);
  const [restoreTarget, setRestoreTarget] = useState<BackupInfo | null>(null);
  const [actionError, setActionError] = useState<string | null>(null);
  const [notice, setNotice] = useState<string | null>(null);
  const requestTokenRef = useRef(0);
  const onStatusChangeRef = useRef(onStatusChange);
  onStatusChangeRef.current = onStatusChange;

  const loadStatus = useCallback(
    async (silent = false) => {
      const token = requestTokenRef.current + 1;
      requestTokenRef.current = token;
      if (!silent) {
        setLoading(true);
        setLoadError(null);
      }
      try {
        const response = await fetchBackupStatus(subject);
        if (token !== requestTokenRef.current) return;
        setStatus(response);
        setLoadError(null);
        onStatusChangeRef.current?.(response);
      } catch (error) {
        if (token !== requestTokenRef.current) return;
        if (!silent) setLoadError(safeErrorMessage(error));
      } finally {
        if (token === requestTokenRef.current && !silent) setLoading(false);
      }
    },
    [subject],
  );

  useEffect(() => {
    void loadStatus();
    return () => {
      requestTokenRef.current += 1;
    };
  }, [loadStatus]);

  const busy = creating || restoring;

  const handleCreate = async () => {
    if (busy) return;
    setCreating(true);
    setActionError(null);
    setNotice(null);
    try {
      const response = await createBackup(subject);
      const name = response.backup?.name ?? '新备份';
      const message = `已创建备份 ${name}（${response.backup?.files_count ?? 0} 个文件）`;
      setNotice(message);
      onNotify?.(message, 'success');
      await loadStatus(true);
    } catch (error) {
      setActionError(`创建备份失败：${safeErrorMessage(error)}`);
    } finally {
      setCreating(false);
    }
  };

  const openRestore = (backup: BackupInfo) => {
    if (busy) return;
    setActionError(null);
    setNotice(null);
    setRestoreTarget(backup);
  };

  const handleConfirmRestore = async () => {
    if (!restoreTarget || restoring) return;
    const backup = restoreTarget;
    setRestoring(true);
    setActionError(null);
    try {
      const response = await restoreBackup(subject, backup.name);
      const message = `已从备份 ${response.restored_from || backup.name} 恢复 ${
        response.restored_files ?? 0
      } 个文件${
        response.safety_backup ? `，已生成安全备份 ${response.safety_backup}` : ''
      }`;
      setNotice(message);
      onNotify?.(message, 'success');
      setRestoreTarget(null);
      onRestored();
      await loadStatus(true);
    } catch (error) {
      setActionError(`恢复失败：${safeErrorMessage(error)}`);
      setRestoreTarget(null);
    } finally {
      setRestoring(false);
    }
  };

  const health = status?.health;
  const issueCount = health?.issue_count ?? health?.issues?.length ?? 0;

  return (
    <>
      <Modal
        title={`备份与恢复 · ${subject}`}
        onClose={onClose}
        width={520}
        className="backup-modal"
        closeDisabled={busy}
      >
        {loading && !status ? (
          <div className="dialog-loading" role="status">
            <span className="spinner spinner-sm" /> 正在读取备份状态…
          </div>
        ) : loadError && !status ? (
          <div className="dialog-error backup-load-error" role="alert">
            <span>读取失败：{loadError}</span>
            <button type="button" className="btn btn-xs" onClick={() => void loadStatus()}>
              <Icon name="refresh" size={12} /> 重试
            </button>
          </div>
        ) : status ? (
          <div className="backup-dialog">
            {actionError ? (
              <div className="dialog-error" role="alert">
                {actionError}
              </div>
            ) : null}
            {notice ? (
              <div className="backup-notice" role="status">
                <Icon name="check" size={13} />
                <span>{notice}</span>
              </div>
            ) : null}

            <section className="backup-section" aria-label="标注文件健康">
              <div className="backup-section-head">
                <span className="backup-section-title">标注文件健康</span>
              </div>
              {health?.ok ? (
                <div className="backup-health is-ok" role="status">
                  <Icon name="check" size={14} />
                  <span>标注文件状态正常</span>
                </div>
              ) : (
                <div className="backup-health is-warning" role="alert">
                  <div className="backup-health-title">
                    <Icon name="alert" size={14} />
                    <span>发现 {issueCount} 条提示</span>
                  </div>
                  {(health?.issues?.length ?? 0) > 0 ? (
                    <ul className="backup-issue-list" aria-label="健康提示">
                      {health!.issues.map((issue, index) => (
                        <li key={`${issue.kind}-${issue.path}-${index}`} className="backup-issue">
                          <div className="backup-issue-head">
                            <span className="backup-issue-kind">
                              {backupIssueKindLabel(issue.kind)}
                            </span>
                            <code className="backup-issue-path" title={issue.path}>
                              {issue.path}
                            </code>
                          </div>
                          {issue.detail ? (
                            <div className="backup-issue-detail">{issue.detail}</div>
                          ) : null}
                        </li>
                      ))}
                    </ul>
                  ) : null}
                  {health?.truncated ? (
                    <div className="backup-issue-more">
                      仅显示前 {health.issues?.length ?? 0} 条
                    </div>
                  ) : null}
                  <div className="backup-note">
                    扫描为只读操作，不会自动改名或删除文件；可从下方备份恢复。
                  </div>
                </div>
              )}
            </section>

            <section className="backup-section" aria-label="备份列表">
              <div className="backup-section-head">
                <span className="backup-section-title">备份</span>
                <button
                  type="button"
                  className="btn btn-xs"
                  disabled={busy}
                  onClick={() => void handleCreate()}
                >
                  {creating ? <span className="spinner spinner-sm" /> : <Icon name="archive" size={12} />}
                  {creating ? '备份中…' : '立即备份'}
                </button>
              </div>
              {status.last_backup ? (
                <div className="backup-last" title={status.last_backup}>
                  最近备份：{formatLastBackupLabel(status.last_backup, status.backups)}
                </div>
              ) : null}
              {status.backups.length === 0 ? (
                <div className="dialog-empty backup-empty">还没有备份</div>
              ) : (
                <ul className="backup-list">
                  {status.backups.map((backup) => (
                    <li key={backup.name} className="backup-row">
                      <div className="backup-row-main">
                        <span className="backup-name" title={backup.name}>
                          {backup.name}
                        </span>
                        <span className="backup-meta">
                          {formatBackupTime(backup.created_at)} · {formatBackupSize(backup.size_bytes)}
                        </span>
                      </div>
                      <button
                        type="button"
                        className="btn btn-xs"
                        disabled={busy}
                        aria-label={`恢复备份 ${backup.name}`}
                        title={`从备份 ${backup.name} 恢复`}
                        onClick={() => openRestore(backup)}
                      >
                        恢复
                      </button>
                    </li>
                  ))}
                </ul>
              )}
              <div className="backup-note">
                写入 .anno/backups，不改动原始影像；恢复前自动备份当前状态，可用撤销恢复。
              </div>
            </section>
          </div>
        ) : null}

        <div className="modal-actions">
          <span className="modal-actions-spacer" />
          <button type="button" className="btn" disabled={busy} onClick={onClose}>
            关闭
          </button>
        </div>
      </Modal>

      {restoreTarget ? (
        <Modal
          title={`恢复备份 ${restoreTarget.name}？`}
          onClose={() => {
            if (!restoring) setRestoreTarget(null);
          }}
          width={390}
          className="backup-restore-modal"
          role="alertdialog"
          closeDisabled={restoring}
        >
          <div className="dialog-message backup-restore-message">
            {`将用备份 ${restoreTarget.name} 替换当前对象标注（templates/series/frames/repeats），会覆盖包括已确认记录在内的当前标注；恢复前会自动备份，可用撤销恢复。`}
          </div>
          <div className="modal-actions">
            <span className="modal-actions-spacer" />
            <button
              type="button"
              className="btn"
              data-autofocus
              disabled={restoring}
              onClick={() => setRestoreTarget(null)}
            >
              取消
            </button>
            <button
              type="button"
              className="btn btn-destructive"
              disabled={restoring}
              onClick={() => void handleConfirmRestore()}
            >
              {restoring ? <span className="spinner spinner-sm" /> : null}
              {restoring ? '正在恢复…' : '恢复并覆盖'}
            </button>
          </div>
        </Modal>
      ) : null}
    </>
  );
}
