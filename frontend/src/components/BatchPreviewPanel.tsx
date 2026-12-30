import type { BatchPreviewResponse } from '../api/types';
import {
  batchFrameOverwritten,
  batchFrameSkipSummary,
  batchPreviewFrameRange,
  batchPreviewOverwrittenTotal,
} from '../lib/batchPreview';
import { Icon } from './Icons';

interface BatchPreviewPanelProps {
  preview: BatchPreviewResponse | null;
  loading: boolean;
  error: string | null;
  onRetry: () => void;
}

const MAX_PREVIEW_FRAMES = 8;

export function BatchPreviewPanel({
  preview,
  loading,
  error,
  onRetry,
}: BatchPreviewPanelProps) {
  if (loading) {
    return (
      <div className="batch-preview is-loading" role="status">
        <span className="spinner spinner-sm" /> 正在统计后续帧…
      </div>
    );
  }
  if (error) {
    return (
      <div className="batch-preview is-error" role="alert">
        <span className="batch-preview-error">{error}</span>
        <button type="button" className="btn btn-xs" onClick={onRetry}>
          <Icon name="refresh" size={12} /> 重试预览
        </button>
      </div>
    );
  }
  if (!preview) return null;

  const overwrittenTotal = batchPreviewOverwrittenTotal(preview);
  const framesWithPlans = preview.frames.filter(
    (frame) =>
      frame.planned.length > 0 || batchFrameOverwritten(frame).length > 0,
  ).length;
  const frameRange = batchPreviewFrameRange(preview.frames);
  const visibleFrames = preview.frames.slice(0, MAX_PREVIEW_FRAMES);
  const remaining = preview.frames.length - visibleFrames.length;

  return (
    <div className="batch-preview" aria-live="polite">
      <div className="batch-preview-summary">
        将生成 <strong>{preview.total_planned}</strong> 条草稿，涉及 {framesWithPlans} 帧；覆盖{' '}
        <strong>{overwrittenTotal}</strong> 条已有草稿；跳过 {preview.total_skipped}{' '}
        条已有/已确认/缺失记录
      </div>
      {frameRange ? (
        <div className="batch-preview-range">
          实际范围：
          {frameRange.total === 1
            ? frameRange.first
            : `${frameRange.first}–${frameRange.last}`}
          {' · '}共 {frameRange.total} 帧
        </div>
      ) : null}
      {preview.count_actual < preview.count_requested ? (
        <div className="batch-preview-note">
          已到序列末尾：请求 {preview.count_requested} 帧，实际可处理 {preview.count_actual} 帧。
        </div>
      ) : null}
      {preview.total_planned === 0 && overwrittenTotal === 0 ? (
        <div className="batch-preview-empty" role="status">
          目标帧没有可生成的草稿。
        </div>
      ) : null}
      {visibleFrames.length > 0 ? (
        <>
          <div className="batch-preview-list-head" aria-hidden="true">
            <span>帧</span>
            <span>计划 / 覆盖</span>
            <span>跳过</span>
          </div>
          <ul className="batch-preview-list">
            {visibleFrames.map((frame) => {
              const overwritten = batchFrameOverwritten(frame);
              return (
                <li key={`${frame.index}-${frame.frame}`} className="batch-preview-row">
                  <span className="batch-preview-frame" title={frame.frame}>
                    {frame.frame}
                  </span>
                  <span className="batch-preview-planned batch-preview-row-planned">
                    {overwritten.length > 0 ? (
                      <>
                        <span className="batch-preview-overwritten">
                          覆盖 {overwritten.join('、')}
                        </span>{' '}
                      </>
                    ) : null}
                    {frame.planned.length > 0 ? (
                      <span>
                        {overwritten.length > 0 ? '计划 ' : ''}
                        {frame.planned.join('、')}
                      </span>
                    ) : null}
                    {overwritten.length === 0 && frame.planned.length === 0 ? (
                      <span>无待生成</span>
                    ) : null}
                  </span>
                  <span
                    className="batch-preview-skipped"
                    title={
                      frame.skipped.length > 0
                        ? frame.skipped
                            .map((entry) => `${entry.vertebra}：${entry.reason}`)
                            .join('\n')
                        : undefined
                    }
                  >
                    {batchFrameSkipSummary(frame.skipped)}
                  </span>
                </li>
              );
            })}
          </ul>
          {remaining > 0 ? (
            <div className="batch-preview-more">
              仅预览前 {visibleFrames.length} 帧，另有 {remaining} 帧
              {frameRange ? `（至 ${frameRange.last}）` : ''}
            </div>
          ) : null}
        </>
      ) : null}
    </div>
  );
}
