import { useCallback, useEffect, useState } from 'react';
import { errorMessage } from '../api/client';
import type { ExportFormat, ExportSummary } from '../api/types';
import { Icon } from './Icons';
import { Modal } from './Modal';

interface ExportDialogProps {
  subject: string;
  repeatActive?: string | null;
  onClose: () => void;
  onExport: (format: ExportFormat, confirmedOnly: boolean) => Promise<string | null>;
  onLoadSummary: () => Promise<ExportSummary>;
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

export function ExportDialog({
  subject,
  repeatActive,
  onClose,
  onExport,
  onLoadSummary,
}: ExportDialogProps) {
  const [busy, setBusy] = useState<ExportFormat | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [summary, setSummary] = useState<ExportSummary | null>(null);
  const [summaryLoading, setSummaryLoading] = useState(true);
  const [summaryError, setSummaryError] = useState<string | null>(null);
  const [confirmedOnly, setConfirmedOnly] = useState(false);

  const loadSummary = useCallback(async () => {
    setSummaryLoading(true);
    setSummaryError(null);
    try {
      setSummary(await onLoadSummary());
    } catch (err) {
      setSummaryError(errorMessage(err));
    } finally {
      setSummaryLoading(false);
    }
  }, [onLoadSummary]);

  useEffect(() => {
    void loadSummary();
  }, [loadSummary]);

  const handleExport = async (format: ExportFormat) => {
    if (busy) return;
    setBusy(format);
    setError(null);
    const result = await onExport(format, confirmedOnly);
    setBusy(null);
    if (result) {
      setError(result);
      return;
    }
    onClose();
  };

  return (
    <Modal title={`导出结果 · ${subject}`} onClose={onClose} width={470} closeDisabled={busy !== null}>
      {repeatActive ? (
        <div className="export-scope-row">
          <span className="chip chip-repeat">
            盲标 {repeatActive} · 导出内容来自原始主标注
          </span>
        </div>
      ) : null}
      <div className="export-preflight" aria-live="polite">
        {summaryLoading ? (
          <div className="export-preflight-loading" role="status">
            <span className="spinner spinner-sm" /> 正在统计导出范围…
          </div>
        ) : summaryError ? (
          <div className="export-preflight-error" role="alert">
            <span>{summaryError}</span>
            <button type="button" className="btn btn-xs" onClick={() => void loadSummary()}>
              <Icon name="refresh" size={12} /> 重试
            </button>
          </div>
        ) : summary ? (
          <>
            <div className="export-preflight-grid">
              <div className="export-preflight-cell">
                <span className="metric-label">帧</span>
                <strong>{summary.frames.total}</strong>
                <span className="export-preflight-sub">
                  已确认 {summary.frames.confirmed} · 部分 {summary.frames.partial} · 草稿{' '}
                  {summary.frames.draft} · 未标注 {summary.frames.none}
                </span>
              </div>
              <div className="export-preflight-cell">
                <span className="metric-label">测量</span>
                <strong>{summary.measurements.total}</strong>
                <span className="export-preflight-sub">
                  已确认 {summary.measurements.confirmed} · 草稿 {summary.measurements.draft}
                </span>
              </div>
              <div className="export-preflight-cell">
                <span className="metric-label">缺失</span>
                <strong>{summary.missing.total}</strong>
                <span className="export-preflight-sub">
                  已确认 {summary.missing.confirmed} · 草稿 {summary.missing.draft}
                </span>
              </div>
              <div className="export-preflight-cell">
                <span className="metric-label">AI 草稿</span>
                <strong>{summary.ai_drafts_total}</strong>
                <span className="export-preflight-sub">
                  含 AI 草稿 {summary.frames.with_ai_drafts} 帧待复核
                </span>
              </div>
            </div>
            {summary.drafts_total > 0 ? (
              <div className="dialog-warning export-warning">
                <Icon name="alert" size={13} />
                <span>
                  {confirmedOnly
                    ? `已开启仅导出已确认记录：将排除 ${summary.drafts_total} 条草稿（含 AI ${summary.ai_drafts_total} 条）。`
                    : `存在 ${summary.drafts_total} 条草稿（含 AI 草稿 ${summary.ai_drafts_total} 条），导出会保留 review_state=draft，不会自动确认。`}
                </span>
              </div>
            ) : (
              <div className="dialog-hint export-ok">已保存记录中没有草稿。</div>
            )}
            <div className="export-preflight-note">
              仅统计主标注，不含盲标副本与未保存候选。
            </div>
          </>
        ) : null}
      </div>

      <div className="export-toggle-row">
        <span>仅导出已确认记录</span>
        <button
          type="button"
          role="switch"
          aria-checked={confirmedOnly}
          aria-label="仅导出已确认记录"
          className={`settings-switch ${confirmedOnly ? 'is-on' : ''}`}
          disabled={busy !== null}
          onClick={() => setConfirmedOnly((value) => !value)}
        >
          <span className="settings-switch-thumb" />
        </button>
      </div>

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
    </Modal>
  );
}
