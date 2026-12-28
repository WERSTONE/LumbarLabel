import { isTauriRuntime } from '../env';
import type {
  BatchApplyRequest,
  BatchApplyResponse,
  BranchDeleteRequest,
  BranchesResponse,
  BranchSaveRequest,
  CarryRequest,
  CarryResponse,
  ConfirmRequest,
  ContextResponse,
  DeleteRequest,
  ExportFormat,
  FramesResponse,
  HealthResponse,
  ImageRequest,
  MissingClearRequest,
  MissingRequest,
  QCResponse,
  RepeatAggregateResponse,
  RepeatCompareRequest,
  RepeatCompareResponse,
  RepeatsResponse,
  SaveMeasurementRequest,
  SaveMeasurementResponse,
  SeriesResponse,
  SubjectsResponse,
  TemplateCreateRequest,
  TemplateCreateResponse,
  TemplateDeleteRequest,
  TemplateSelectRequest,
  TemplatesResponse,
} from './types';

function resolveApiBase(): string {
  const configured = (import.meta.env.VITE_API_BASE as string | undefined)?.trim();
  if (configured) return configured.replace(/\/+$/, '');
  // Tauri's bundled webview knows nothing about the Vite dev proxy, so talk
  // to the local sidecar directly. Override with VITE_API_BASE if needed.
  if (isTauriRuntime()) return 'http://127.0.0.1:8765/api';
  return '/api';
}

export const API_BASE = resolveApiBase();

export class ApiError extends Error {
  status: number;
  detail: string;
  payload: unknown;

  constructor(status: number, message: string, detail = '', payload: unknown = null) {
    super(message);
    this.name = 'ApiError';
    this.status = status;
    this.detail = detail;
    this.payload = payload;
  }
}

export function apiUrl(path: string, params?: Record<string, string | number | boolean | undefined | null>): string {
  const normalized = path.startsWith('/') ? path : `/${path}`;
  let query = '';
  if (params) {
    const search = new URLSearchParams();
    for (const [key, value] of Object.entries(params)) {
      if (value === undefined || value === null) continue;
      search.set(key, String(value));
    }
    const text = search.toString();
    if (text) query = `?${text}`;
  }
  return `${API_BASE}${normalized}${query}`;
}

export function buildImageUrl(request: ImageRequest): string {
  return apiUrl('/image', {
    subject: request.subject,
    series: request.series,
    frame: request.frame,
    mode: request.mode ?? 'display',
    invert: request.invert ? 1 : 0,
    enhance: request.enhance === false ? 0 : 1,
    denoise: request.denoise ? 1 : 0,
    temporal_window: request.temporal_window ?? 0,
    repeat: request.repeat,
    _: request.nonce,
  });
}

export function errorMessage(error: unknown): string {
  if (error instanceof ApiError) return error.message;
  if (error instanceof Error) return error.message;
  return String(error);
}

async function parseError(response: Response): Promise<ApiError> {
  let payload: unknown = null;
  let bodyError = '';
  let detail = '';
  try {
    const text = await response.text();
    if (text) {
      try {
        payload = JSON.parse(text) as unknown;
      } catch {
        bodyError = text.slice(0, 300);
      }
      if (payload && typeof payload === 'object') {
        const record = payload as Record<string, unknown>;
        if (typeof record.error === 'string') bodyError = record.error;
        if (typeof record.detail === 'string') detail = record.detail;
        else if (record.detail != null) detail = JSON.stringify(record.detail);
      }
    }
  } catch {
    // ignore body parsing failures
  }
  const base = bodyError || response.statusText || `HTTP ${response.status}`;
  const message = detail && detail !== bodyError ? `${base}：${detail}` : base;
  return new ApiError(response.status, message, detail, payload);
}

async function request<T>(path: string, init?: RequestInit): Promise<T> {
  const url = path.startsWith('http') ? path : `${API_BASE}${path}`;
  let response: Response;
  try {
    response = await fetch(url, init);
  } catch (error) {
    const detail = error instanceof Error ? error.message : String(error);
    throw new ApiError(
      0,
      '无法连接本地 API 服务，请确认服务已启动（127.0.0.1:8765）。',
      detail,
    );
  }
  if (!response.ok) throw await parseError(response);
  if (response.status === 204) return undefined as T;
  const text = await response.text();
  if (!text) return undefined as T;
  try {
    return JSON.parse(text) as T;
  } catch {
    throw new ApiError(response.status, 'API 返回了无法解析的数据。', text.slice(0, 200));
  }
}

function jsonInit(method: string, body?: unknown): RequestInit {
  return {
    method,
    headers: { 'Content-Type': 'application/json' },
    body: body === undefined ? undefined : JSON.stringify(body),
  };
}

export function fetchHealth(): Promise<HealthResponse> {
  return request<HealthResponse>('/health');
}

export function fetchSubjects(): Promise<SubjectsResponse> {
  return request<SubjectsResponse>('/subjects');
}

export function fetchSeries(subject: string): Promise<SeriesResponse> {
  return request<SeriesResponse>(`/series?${new URLSearchParams({ subject }).toString()}`);
}

export function fetchFrames(params: {
  subject: string;
  series: string;
  offset?: number;
  limit?: number;
  status?: string;
}): Promise<FramesResponse> {
  const search = new URLSearchParams({
    subject: params.subject,
    series: params.series,
    offset: String(params.offset ?? 0),
    limit: String(params.limit ?? 5000),
  });
  if (params.status) search.set('status', params.status);
  return request<FramesResponse>(`/frames?${search.toString()}`);
}

export function fetchContext(params: {
  subject: string;
  series: string;
  frame: string;
  repeat?: string;
}): Promise<ContextResponse> {
  const search = new URLSearchParams({
    subject: params.subject,
    series: params.series,
    frame: params.frame,
  });
  if (params.repeat) search.set('repeat', params.repeat);
  return request<ContextResponse>(`/context?${search.toString()}`);
}

export function saveMeasurement(body: SaveMeasurementRequest): Promise<SaveMeasurementResponse> {
  return request<SaveMeasurementResponse>('/measurements/save', jsonInit('POST', body));
}

export function confirmMeasurements(body: ConfirmRequest): Promise<{ frame?: unknown }> {
  return request<{ frame?: unknown }>('/measurements/confirm', jsonInit('POST', body));
}

export function deleteMeasurement(body: DeleteRequest): Promise<{ frame?: unknown }> {
  return request<{ frame?: unknown }>('/measurements/delete', jsonInit('POST', body));
}

export function markMissing(body: MissingRequest): Promise<{ frame?: unknown; ok?: boolean }> {
  return request<{ frame?: unknown; ok?: boolean }>('/missing', jsonInit('POST', body));
}

export function clearMissing(body: MissingClearRequest): Promise<{ frame?: unknown; ok?: boolean }> {
  return request<{ frame?: unknown; ok?: boolean }>('/missing/clear', jsonInit('POST', body));
}

export function createTemplate(body: TemplateCreateRequest): Promise<TemplateCreateResponse> {
  return request<TemplateCreateResponse>('/templates', jsonInit('POST', body));
}

export function deleteTemplate(body: TemplateDeleteRequest): Promise<TemplatesResponse> {
  return request<TemplatesResponse>('/templates/delete', jsonInit('POST', body));
}

export function batchApplyMeasurements(body: BatchApplyRequest): Promise<BatchApplyResponse> {
  return request<BatchApplyResponse>('/measurements/batch_apply', jsonInit('POST', body));
}

export function carryPreviousFrame(body: CarryRequest): Promise<CarryResponse> {
  return request<CarryResponse>('/measurements/carry', jsonInit('POST', body));
}

export function fetchBranches(params: {
  subject: string;
  series: string;
}): Promise<BranchesResponse> {
  const search = new URLSearchParams({ subject: params.subject, series: params.series });
  return request<BranchesResponse>(`/branches?${search.toString()}`);
}

export function saveBranch(body: BranchSaveRequest): Promise<BranchesResponse> {
  return request<BranchesResponse>('/branches', jsonInit('POST', body));
}

export function deleteBranch(body: BranchDeleteRequest): Promise<BranchesResponse> {
  return request<BranchesResponse>('/branches/delete', jsonInit('POST', body));
}

export function fetchQc(params: { subject: string; limit?: number }): Promise<QCResponse> {
  const search = new URLSearchParams({
    subject: params.subject,
    limit: String(params.limit ?? 100),
  });
  return request<QCResponse>(`/qc?${search.toString()}`);
}

export function fetchRepeats(params: {
  subject: string;
  series: string;
  frame: string;
}): Promise<RepeatsResponse> {
  const search = new URLSearchParams({
    subject: params.subject,
    series: params.series,
    frame: params.frame,
  });
  return request<RepeatsResponse>(`/repeats?${search.toString()}`);
}

export function fetchRepeatCompare(body: RepeatCompareRequest): Promise<RepeatCompareResponse> {
  const search = new URLSearchParams({
    subject: body.subject,
    series: body.series,
    frame: body.frame,
    repeat: body.repeat,
  });
  return request<RepeatCompareResponse>(`/repeats/compare?${search.toString()}`);
}

export function fetchRepeatAggregate(subject: string): Promise<RepeatAggregateResponse> {
  const search = new URLSearchParams({ subject });
  return request<RepeatAggregateResponse>(`/repeats/aggregate?${search.toString()}`);
}

export function exportUrl(subject: string, format: ExportFormat): string {
  return apiUrl('/export', { subject, format });
}

export async function downloadExport(
  subject: string,
  format: ExportFormat,
): Promise<{ blob: Blob; filename: string }> {
  const url = exportUrl(subject, format);
  let response: Response;
  try {
    response = await fetch(url);
  } catch (error) {
    const detail = error instanceof Error ? error.message : String(error);
    throw new ApiError(
      0,
      '无法连接本地 API 服务，无法导出结果。',
      detail,
    );
  }
  if (!response.ok) throw await parseError(response);
  const disposition = response.headers.get('Content-Disposition') ?? '';
  const match = /filename\*?=(?:UTF-8''|")?([^";]+)/i.exec(disposition);
  const filename = match?.[1] ? decodeURIComponent(match[1].replace(/"/g, '')) : `${subject}_export.zip`;
  return { blob: await response.blob(), filename };
}

/**
 * Persist the active template variant for the subject. If the sidecar is an
 * older build without this endpoint, keep the local selection (the chosen
 * version/source is still sent with every save).
 */
export async function trySelectTemplate(body: TemplateSelectRequest): Promise<boolean> {
  try {
    const response = await fetch(`${API_BASE}/templates/select`, jsonInit('POST', body));
    if (response.ok) return true;
    return false;
  } catch {
    return false;
  }
}
