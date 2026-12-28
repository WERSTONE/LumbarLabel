import { useState } from 'react';
import type { ExportFormat } from '../api/types';
import { Icon } from './Icons';
import { Modal } from './Modal';

interface ExportDialogProps {
  subject: string;
  onClose: () => void;
  onExport: (format: ExportFormat) => Promise<string | null>;
}

const FORMATS: Array<{
  format: ExportFormat;
  title: string;
  description: string;
}> = [
  { format: 'csv', title: '测量表 (CSV)', description: '导出全部序列/帧的测量指标、状态与 QC 字段。' },
  { format: 'labelme', title: 'LabelMe JSON', description: '按帧导出多边形/轮廓标注，便于通用标注工具查看。' },
  { format: 'branches', title: '动作分支 (CSV)', description: '导出动作分支、α 角度与归一化进度 u。' },
  { format: 'all', title: '全部结果 (ZIP)', description: '包含 CSV、LabelMe、动作分支与汇总报告。' },
];

export function ExportDialog({ subject, onClose, onExport }: ExportDialogProps) {
  const [busy, setBusy] = useState<ExportFormat | null>(null);
  const [error, setError] = useState<string | null>(null);

  const handleExport = async (format: ExportFormat) => {
    if (busy) return;
    setBusy(format);
    setError(null);
    const result = await onExport(format);
    setBusy(null);
    if (result) {
      setError(result);
      return;
    }
    onClose();
  };

  return (
    <Modal title={`导出结果 · ${subject}`} onClose={onClose} width={450} closeDisabled={busy !== null}>
      <div className="export-list">
        {FORMATS.map((item, index) => (
          <button
            key={item.format}
            type="button"
            className="export-option"
            data-autofocus={index === 0 ? '' : undefined}
            disabled={busy !== null}
            onClick={() => void handleExport(item.format)}
          >
            <span className="export-option-icon" aria-hidden="true">
              {busy === item.format ? <span className="spinner spinner-sm" /> : <Icon name="download" size={16} />}
            </span>
            <span className="export-option-text">
              <strong>{item.title}</strong>
              <span>{item.description}</span>
            </span>
            <span className="export-option-action">{busy === item.format ? '生成中…' : '下载 ZIP'}</span>
          </button>
        ))}
      </div>
      {error ? (
        <div className="dialog-error" role="alert">
          {error}
        </div>
      ) : null}
      <div className="dialog-hint export-hint">
        导出文件会在临时目录生成并打包为 ZIP；标注源文件不会被修改。
      </div>
    </Modal>
  );
}
