import type { Vertebra } from './core';

// ---------------------------------------------------------------------------
// Built-in agent assistant
// ---------------------------------------------------------------------------
export type AgentTask =
  | 'annotate_vertebra'
  | 'annotate_frame'
  | 'review'
  | 'track_frames'
  | 'adjust_annotation';
export type AgentJobStatus = 'queued' | 'running' | 'completed' | 'partial' | 'failed' | 'cancelled';

export interface AgentConfig {
  enabled: boolean;
  configured: boolean;
  provider: string;
  base_url: string;
  model: string;
  has_api_key: boolean;
  key_source: 'env' | 'file' | 'none';
  max_steps: number;
  timeout_s: number;
}

export interface AgentConfigUpdate {
  enabled?: boolean;
  base_url?: string;
  model?: string;
  api_key?: string;
  clear_api_key?: boolean;
  max_steps?: number;
  timeout_s?: number;
}

export interface AgentTestResult {
  ok: boolean;
  error?: string;
  message?: string;
  models?: string[];
  model_available?: boolean | null;
}

export interface AgentActionCandidate {
  vertebra: string;
  cx: number;
  cy: number;
  lam: number;
  phi_deg: number;
  angle_deg?: number;
  sign?: number;
  template_version?: number | null;
  template_source?: string | null;
  input_mode?: string | null;
  score?: number | null;
  confidence?: number | null;
  source?: string | null;
}

export interface AgentActionData {
  action?: string;
  tool?: string;
  frame?: string | null;
  series?: string | null;
  vertebra?: string | null;
  /** 1-based model round that produced this event (optional, backend may omit). */
  round?: number | null;
  /** Optional per-step model latency in milliseconds. */
  model_ms?: number;
  /** Optional per-step tool execution latency in milliseconds. */
  tool_ms?: number;
  before?: Partial<AgentActionCandidate> | null;
  transform?: AgentActionCandidate | null;
  candidates?: AgentActionCandidate[];
  delta?: {
    dx?: number;
    dy?: number;
    scale_factor?: number;
    rotate_deg?: number;
  } | null;
  preview_version?: number | null;
  reason?: string | null;
  note?: string | null;
  status?: string | null;
  message?: string | null;
  detail?: string | null;
  warnings?: string[] | null;
  score?: number | null;
  confidence?: number | null;
  source?: string | null;
  conflict?: string | null;
  skipped?: Array<{ vertebra: string; reason: string }>;
  fit?: {
    score?: number;
    initial_score?: number;
    improvement?: number;
    alternatives?: unknown[];
    [k: string]: unknown;
  } | null;
  [key: string]: unknown;
}

export interface AgentToolEvent {
  seq: number;
  updated_seq?: number;
  kind: string;
  name: string;
  title: string;
  detail: string;
  status: 'running' | 'done' | 'error' | string;
  time: number;
  data?: AgentActionData | null;
}

export interface AgentFrameSummary {
  frame: string;
  pending: string[];
  drafts: number;
  missing: number;
  skipped: boolean;
}

export interface AgentDraft {
  vertebra: string;
  frame: string;
  series: string;
  angle_deg?: number | null;
  lam?: number | null;
  cx?: number | null;
  cy?: number | null;
  review_state?: string;
  source?: string;
  template_version?: number | null;
  template_source?: string | null;
  edge_score?: number | null;
  input_mode?: string | null;
}

export interface AgentMissing {
  vertebra: string;
  frame: string;
  reason: string;
  note?: string;
  review_state?: string;
  source?: string;
}

export interface AgentUsage {
  prompt_tokens: number;
  completion_tokens: number;
  total_tokens: number;
}

export interface AgentModelRound {
  round?: number;
  model_ms?: number;
  tool_ms?: number;
  prompt_tokens?: number;
  completion_tokens?: number;
  total_tokens?: number;
  [key: string]: unknown;
}

export interface AgentJobResult {
  drafts: AgentDraft[];
  missing: AgentMissing[];
  warnings: string[];
  message: string;
  usage: AgentUsage;
  history_recorded: boolean;
  history_label: string | null;
  frames?: AgentFrameSummary[];
  model_note?: string | null;
  /** Optional per-round latency/usage breakdown added by newer backends. */
  model_rounds?: AgentModelRound[];
}

export interface AgentJobSnapshot {
  id: string;
  subject: string;
  series: string;
  frame: string;
  repeat: string | null;
  task: AgentTask;
  vertebra: string | null;
  instruction?: string | null;
  frame_count?: number;
  target_frames?: string[];
  status: AgentJobStatus;
  created_at: number;
  started_at: number | null;
  finished_at: number | null;
  step: number;
  max_steps: number;
  step_limit_reached?: boolean;
  cancel_requested: boolean;
  paused?: boolean;
  /** Pause requested but the worker has not reached a safe boundary yet. */
  pause_pending?: boolean;
  progress: number;
  events: AgentToolEvent[];
  next_seq: number;
  result: AgentJobResult;
  error: string | null;
  preview_version: number;
  has_preview: boolean;
}

export interface AgentJobsResponse {
  jobs: AgentJobSnapshot[];
}

export interface AgentTrackPreflightFrame {
  frame: string;
  pending: string[];
  skipped: boolean;
  reason: '' | 'already_recorded' | 'no_template' | string;
}

export interface AgentTrackPreflight {
  subject: string;
  series: string;
  frame: string;
  requested_frame_count: number;
  frame_count: number;
  total_pending: number;
  skipped_frames: number;
  frames: AgentTrackPreflightFrame[];
}

export interface AgentCapabilityTestResult {
  ok: boolean;
  tool_calling: boolean;
  vision: boolean;
  detected_color?: string | null;
  message?: string;
  error?: string;
}

export interface AgentJobRequest {
  subject: string;
  series: string;
  frame: string;
  task: AgentTask;
  vertebra?: Vertebra;
  instruction?: string;
  repeat?: string;
  frame_count?: number;
}
