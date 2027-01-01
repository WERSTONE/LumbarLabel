import { useEffect, useState } from 'react';
import { buildAgentPreviewUrl } from '../../api/client';
import type { AgentJobSnapshot } from '../../api/types';
import { Icon } from '../Icons';

export function AgentPreviewPanel({
  job,
}: {
  job: AgentJobSnapshot;
}) {
  const [state, setState] = useState<'loading' | 'loaded' | 'error'>('loading');
  const src = buildAgentPreviewUrl(job.id, job.preview_version);
  useEffect(() => {
    setState('loading');
  }, [src]);
  const failed = state === 'error';
  const loaded = state === 'loaded';
  return (
    <div
      className={`agent-preview${failed ? ' is-fallback' : ''}${
        !failed && !loaded ? ' is-loading' : ''
      }${loaded ? ' is-loaded' : ''}`}
    >
      {failed ? (
        <div className="agent-preview-fallback" role="status">
          <Icon name="alert" size={14} />
          <span>预览不可用</span>
        </div>
      ) : (
        <>
          {!loaded ? (
            <div className="agent-preview-skeleton" role="status">
              <span className="spinner spinner-sm" aria-hidden="true" />
              <span>预览加载中…</span>
            </div>
          ) : null}
          <img
            key={job.preview_version}
            src={src}
            alt={job.repeat ? `盲标 ${job.repeat} · AI 预览图` : 'AI 预览图'}
            loading="lazy"
            decoding="async"
            onLoad={() => setState('loaded')}
            onError={() => setState('error')}
          />
        </>
      )}
    </div>
  );
}
