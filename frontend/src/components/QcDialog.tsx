import { useCallback, useEffect, useState } from 'react';
import type { QCIssue } from '../api/types';
import { errorMessage } from '../api/client';
import { formatQcValue, qcKindLabel } from '../state';
import { Icon } from './Icons';
import { Modal } from './Modal';

interface QcDialogProps {
  subject: string;
  onClose: () => void;
  loadIssues: () => Promise<QCIssue[]>;
  onJump: (issue: QCIssue) => void;
}

export function QcDialog({ subject, onClose, loadIssues, onJump }: QcDialogProps) {
  const [issues, setIssues] = useState<QCIssue[]>([]);
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState<string | null>(null);

  const load = useCallback(async () => {
    setLoading(true);
    setError(null);
    try {
      const result = await loadIssues();
      setIssues(result);
    } catch (err) {
      setError(errorMessage(err));
    } finally {
      setLoading(false);
    }
  }, [loadIssues]);

  useEffect(() => {
    void load();
  }, [load]);

  return (
    <Modal title={`可疑帧检查 · ${subject}`} onClose={onClose} width={790} className="qc-modal">
      <div className="qc-toolbar">
        <span className="muted-inline">
          {loading ? '正在扫描可疑帧…' : `共 ${issues.length} 条提示（仅提示，不修改标注）`}
        </span>
        <span className="modal-actions-spacer" />
        <button
          type="button"
          className="btn btn-sm"
          disabled={loading}
          data-autofocus
          onClick={() => void load()}
        >
          <Icon name="refresh" size={13} /> 重新扫描
        </button>
      </div>
      {error ? (
        <div className="dialog-error" role="alert">
          {error}
        </div>
      ) : null}
      {loading ? (
        <div className="dialog-loading">
          <span className="spinner spinner-sm" /> 扫描全部序列的可疑标注…
        </div>
      ) : issues.length === 0 ? (
        <div className="dialog-empty">
          <Icon name="qc" size={22} />
          <span>未发现可疑帧。</span>
        </div>
      ) : (
        <div className="data-table-wrap qc-table-wrap">
          <table className="data-table qc-table">
            <thead>
              <tr>
                <th scope="col">序列</th>
                <th scope="col">帧</th>
                <th scope="col">椎体</th>
                <th scope="col">类型</th>
                <th scope="col">当前值</th>
                <th scope="col">参考</th>
                <th scope="col">说明</th>
                <th scope="col" aria-label="操作" />
              </tr>
            </thead>
            <tbody>
              {issues.map((issue, index) => (
                <tr
                  key={`${issue.series}-${issue.frame}-${issue.vertebra}-${issue.kind}-${index}`}
                  title="双击跳转到该帧"
                  onDoubleClick={() => {
                    onJump(issue);
                    onClose();
                  }}
                >
                  <td className="cell-muted">{issue.series}</td>
                  <td className="cell-mono">{issue.frame}</td>
                  <td className="cell-strong">{issue.vertebra}</td>
                  <td>{qcKindLabel(issue.kind)}</td>
                  <td className="num-right">{formatQcValue(issue)}</td>
                  <td className="cell-muted">{issue.reference}</td>
                  <td className="cell-message">{issue.message}</td>
                  <td className="cell-action">
                    <button
                      type="button"
                      className="btn btn-xs"
                      onClick={() => {
                        onJump(issue);
                        onClose();
                      }}
                    >
                      跳转
                    </button>
                  </td>
                </tr>
              ))}
            </tbody>
          </table>
        </div>
      )}
    </Modal>
  );
}
