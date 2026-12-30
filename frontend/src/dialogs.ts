import { VERTEBRAE, type FrameDetail, type Vertebra } from './api/types';

export type DialogState =
  | { type: 'missing'; vertebra: Vertebra }
  | { type: 'delete'; vertebra: Vertebra }
  | { type: 'deleteTemplate'; vertebra: Vertebra; sourceImage: string }
  | { type: 'batch'; vertebra: Vertebra }
  | { type: 'carry' }
  | { type: 'confirmFrame' }
  | {
      type: 'overwriteConfirm';
      action: 'confirmCurrent' | 'flip';
      vertebra: Vertebra;
      advance?: boolean;
    }
  | { type: 'branches' }
  | { type: 'qc' }
  | { type: 'reviewQueue' }
  | { type: 'leaveRepeat'; nextSeries: string }
  | { type: 'leaveRepeatSubject'; nextSubject: string }
  | { type: 'export' }
  | { type: 'repeats' }
  | { type: 'repeatCompare'; repeat: string }
  | { type: 'repeatAggregate' }
  | { type: 'shortcuts' }
  | { type: 'settings' }
  | { type: 'command' }
  | { type: 'backup' }
  | { type: 'templateImport'; initialMode?: 'subjects' | 'library' }
  | { type: 'curves' }
  | { type: 'history' }
  | { type: 'mcpConfig'; returnTo?: 'settings' }
  | null;

export function frameDraftEntries(
  detail: FrameDetail | undefined,
): Array<{ vertebra: string; ai: boolean }> {
  if (!detail) return [];
  const entries: Array<{ vertebra: string; ai: boolean }> = [];
  const collect = (records: Record<string, { review_state?: string; source?: string }> | undefined) => {
    if (!records) return;
    for (const [vertebra, record] of Object.entries(records)) {
      if (record?.review_state !== 'draft') continue;
      entries.push({
        vertebra,
        ai: Boolean(record.source?.toLowerCase().startsWith('llm')),
      });
    }
  };
  collect(detail.vertebrae);
  collect(detail.missing);
  return entries.sort(
    (a, b) =>
      VERTEBRAE.indexOf(a.vertebra as Vertebra) - VERTEBRAE.indexOf(b.vertebra as Vertebra),
  );
}

export function confirmFrameMessage(entries: Array<{ vertebra: string; ai: boolean }>): string {
  const list = entries
    .map((entry) => `${entry.vertebra}${entry.ai ? '（AI）' : ''}`)
    .join('、');
  return `将确认当前帧的 ${entries.length} 条草稿：${list}。未记录椎体保持不变；可用撤销恢复。`;
}
