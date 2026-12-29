import type { AgentJobSnapshot, AgentJobStatus, AgentToolEvent } from '../api/types';

export function isAgentRunning(job: AgentJobSnapshot | null): boolean {
  return Boolean(job && (job.status === 'queued' || job.status === 'running'));
}

export function reachedStepLimit(job: AgentJobSnapshot): boolean {
  if (job.status === 'partial') return true;
  return job.status === 'completed' && job.step_limit_reached === true;
}

export function effectiveAgentStatus(job: AgentJobSnapshot): AgentJobStatus {
  return reachedStepLimit(job) ? 'partial' : job.status;
}

export function dedupeAgentWarnings(warnings: readonly string[]): string[] {
  const seen = new Set<string>();
  const result: string[] = [];
  for (const warning of warnings) {
    const key = warning.trim();
    if (!key || seen.has(key)) continue;
    seen.add(key);
    result.push(warning);
  }
  return result;
}

export interface AgentEventDisplay {
  event: AgentToolEvent;
  count: number;
}

export function foldAgentEvents(events: readonly AgentToolEvent[]): AgentEventDisplay[] {
  const result: AgentEventDisplay[] = [];
  for (const event of events) {
    const previous = result[result.length - 1];
    if (
      previous &&
      previous.event.name === event.name &&
      previous.event.title === event.title &&
      previous.event.status === event.status &&
      previous.event.detail === event.detail
    ) {
      result[result.length - 1] = { ...previous, count: previous.count + 1 };
    } else {
      result.push({ event, count: 1 });
    }
  }
  return result;
}
