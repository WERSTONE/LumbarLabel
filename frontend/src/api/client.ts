import { isTauriRuntime } from '../env';
import type {
  ConfirmRequest,
  ContextResponse,
  DeleteRequest,
  FramesResponse,
  HealthResponse,
  ImageRequest,
  MissingRequest,
  SaveMeasurementRequest,
  SaveMeasurementResponse,
  SeriesResponse,
  SubjectsResponse,
  TemplateSelectRequest,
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
}): Promise<ContextResponse> {
  const search = new URLSearchParams({
    subject: params.subject,
    series: params.series,
    frame: params.frame,
  });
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

export function markMissing(body: MissingRequest): Promise<{ frame?: unknown }> {
  return request<{ frame?: unknown }>('/missing', jsonInit('POST', body));
}

/**
 * Best-effort persistence of the active template variant. The current API
 * contract does not define this endpoint; a 404/405 simply keeps the local
 * selection (the chosen version/source is still sent with every save).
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
