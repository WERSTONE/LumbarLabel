import { isTauriRuntime } from '../env';
import type {
  AgentCapabilityTestResult,
  AgentConfig,
  AgentConfigUpdate,
  AgentJobRequest,
  AgentJobSnapshot,
  AgentJobsResponse,
  AgentTestResult,
  AgentTrackPreflight,
  BackupCreateResponse,
  BackupRestoreResponse,
  BackupStatusResponse,
  BatchApplyRequest,
  BatchApplyResponse,
  BatchPreviewRequest,
  BatchPreviewResponse,
  BranchDeleteRequest,
  BranchesResponse,
  BranchSaveRequest,
  CarryRequest,
  CarryResponse,
  ConfirmRequest,
  ContextResponse,
  CurvesResponse,
  DataRootResponse,
  DataRootScanResponse,
  DeleteRequest,
  ExportFormat,
  ExportHistoryResponse,
  ExportScope,
  ExportSummary,
  FramesResponse,
  GuidanceResponse,
  HealthResponse,
  HistoryLogResponse,
  HistoryMutationResponse,
  HistoryResponse,
  ImageRequest,
  McpClientKind,
  McpConfigResponse,
  MissingClearRequest,
  MissingRequest,
  QCQuery,
  QCResponse,
  QCSettingsResponse,
  QCThresholds,
  RepeatAggregateResponse,
  RepeatCompareRequest,
  RepeatCompareResponse,
  RepeatDeleteRequest,
  RepeatDeleteResponse,
  RepeatsResponse,
  ReviewQueueQuery,
  ReviewQueueResponse,
  SaveMeasurementRequest,
  SaveMeasurementResponse,
  SeriesResponse,
  SubjectsResponse,
  TemplateCreateRequest,
  TemplateCreateResponse,
  TemplateDeleteRequest,
  TemplateImportRequest,
  TemplateImportResponse,
  TemplateLibraryDeleteResponse,
  TemplateLibraryImportRequest,
  TemplateLibraryImportResponse,
  TemplateLibraryResponse,
  TemplateLibrarySaveRequest,
  TemplateLibrarySaveResponse,
  TemplateListResponse,
  TemplateSelectRequest,
  TemplatesResponse,
  Transform,
  Vertebra,
} from './types';

const TOKEN_HEADER = 'X-LumbarLabel-Token';
const API_CONFIG_TIMEOUT_MS = 3000;
const REQUEST_TIMEOUT_MS = 20000;

export interface ApiConfigResponse {
  api_base: string;
  token?: string | null;
}

function stripApiBase(value: string): string {
  const trimmed = value.trim();
  if (!trimmed) return '/api';
  return trimmed.replace(/\/+$/, '');
}

function configuredEnvBase(): string {
  const configured = (import.meta.env.VITE_API_BASE as string | undefined)?.trim();
  return configured ? stripApiBase(configured) : '';
}

function defaultBrowserBase(): string {
  return configuredEnvBase() || '/api';
}

function defaultTauriFallbackBase(): string {
  // Used if get_api_config fails/times out; paired with no token so the boot
  // error screen can explain the connection/auth state instead of hanging.
  return configuredEnvBase() || 'http://127.0.0.1:8765/api';
}

export let API_BASE = isTauriRuntime() ? defaultTauriFallbackBase() : defaultBrowserBase();
let apiToken: string | null = null;
let apiConfigError: string | null = null;

export function getApiBase(): string {
  return API_BASE;
}

export function getApiToken(): string | null {
  return apiToken;
}

export function hasApiToken(): boolean {
  return Boolean(apiToken);
}

export function getApiConfigError(): string | null {
  return apiConfigError;
}

function withTimeout<T>(promise: Promise<T>, timeoutMs: number): Promise<T> {
  return new Promise<T>((resolve, reject) => {
    let settled = false;
    const timer = window.setTimeout(() => {
      if (settled) return;
      settled = true;
      reject(new Error('获取本地 API 配置超时'));
    }, Math.max(1, timeoutMs));
    promise.then(
      (value) => {
        if (settled) return;
        settled = true;
        window.clearTimeout(timer);
        resolve(value);
      },
      (error) => {
        if (settled) return;
        settled = true;
        window.clearTimeout(timer);
        reject(error);
      },
    );
  });
}

/**
 * Resolve API base/token before the first React render.
 * - Browser: VITE_API_BASE or /api, no token.
 * - Tauri: invoke('get_api_config') from the Rust shell; on failure/timeout
 *   fall back to the default loopback base without a token so the app still
 *   renders and can show a clear connection/auth error state.
 */
export async function initializeApiConfig(options?: { timeoutMs?: number }): Promise<void> {
  apiConfigError = null;
  if (!isTauriRuntime()) {
    API_BASE = defaultBrowserBase();
    apiToken = null;
    return;
  }
  const timeoutMs = options?.timeoutMs ?? API_CONFIG_TIMEOUT_MS;
  try {
    const core = await import('@tauri-apps/api/core');
    const config = await withTimeout(
      core.invoke<ApiConfigResponse>('get_api_config'),
      timeoutMs,
    );
    if (!config || typeof config.api_base !== 'string' || !config.api_base.trim()) {
      throw new Error('get_api_config 返回了无效配置');
    }
    API_BASE = stripApiBase(config.api_base);
    apiToken =
      typeof config.token === 'string' && config.token.trim()
        ? config.token.trim()
        : null;
  } catch (error) {
    API_BASE = defaultTauriFallbackBase();
    apiToken = null;
    apiConfigError = error instanceof Error ? error.message : String(error);
  }
}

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

function buildApiUrl(
  path: string,
  params?: Record<string, string | number | boolean | undefined | null>,
  includeToken = true,
): string {
  const normalized = path.startsWith('/') ? path : `/${path}`;
  const search = new URLSearchParams();
  if (params) {
    for (const [key, value] of Object.entries(params)) {
      if (value === undefined || value === null) continue;
      search.set(key, String(value));
    }
  }
  if (includeToken && apiToken && !search.has('token')) {
    search.set('token', apiToken);
  }
  const text = search.toString();
  return `${API_BASE}${normalized}${text ? `?${text}` : ''}`;
}

export function apiUrl(
  path: string,
  params?: Record<string, string | number | boolean | undefined | null>,
): string {
  return buildApiUrl(path, params, true);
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

export function buildThumbnailUrl(
  request: ImageRequest,
  maxSize = 160,
): string {
  return apiUrl('/image', {
    subject: request.subject,
    series: request.series,
    frame: request.frame,
    mode: 'display',
    invert: request.invert ? 1 : 0,
    enhance: request.enhance === false ? 0 : 1,
    denoise: request.denoise ? 1 : 0,
    temporal_window: request.temporal_window ?? 0,
    repeat: request.repeat,
    max_size: maxSize,
    _: request.nonce,
  });
}

function apiConnectionHost(): string {
  const base = API_BASE.trim();
  if (!/^https?:\/\//i.test(base)) return '';
  try {
    const host = new URL(base).host;
    return host ? `（${host}）` : '';
  } catch {
    return '';
  }
}

function apiConnectionMessage(action?: string): string {
  const host = apiConnectionHost();
  if (action) {
    return `无法连接本地 API 服务${host}，${action}；请确认服务已启动。`;
  }
  return `无法连接本地 API 服务${host}，请确认服务已启动。`;
}

/** Translate common raw OS/Python errors left by older sidecars into Chinese. */
function friendlySystemError(text: string): string | null {
  if (!text) return null;
  const winMatch = /\[?WinError\s*(\d+)\]?/i.exec(text);
  if (winMatch) {
    const code = Number(winMatch[1]);
    if (code === 183) return '目标文件已存在，已取消以避免覆盖。';
    if (code === 2 || code === 3) return '找不到指定的文件或目录，请检查路径后重试。';
    if (code === 5) return '没有访问权限，请检查文件或目录权限后重试。';
    if (code === 32) return '文件正被其他程序占用，请关闭后重试。';
    if (code === 112) return '磁盘空间不足，请清理空间后重试。';
    return '文件系统操作失败，请检查文件是否被占用或权限是否足够后重试。';
  }
  const errnoMatch = /\[?Errno\s*(\d+)\]?/i.exec(text);
  if (errnoMatch) {
    const code = Number(errnoMatch[1]);
    if (code === 10061 || code === 111) {
      return '无法连接本地 API 服务，请确认服务已启动。';
    }
    if (code === 10049 || code === 99) {
      return '本地 API 服务地址无效，请检查服务配置。';
    }
    if (code === 10060 || code === 110) {
      return '连接本地 API 服务超时，请确认服务响应后重试。';
    }
    if (code === 2) return '找不到指定的文件或目录，请检查路径后重试。';
    if (code === 13) return '没有访问权限，请检查文件或目录权限后重试。';
    if (code === 17) return '目标文件已存在，已取消以避免覆盖。';
    return '系统操作失败，请检查文件路径与权限后重试。';
  }
  if (/WinError/i.test(text)) {
    return '文件系统操作失败，请检查文件是否被占用或权限是否足够后重试。';
  }
  if (/Errno/i.test(text)) {
    return '系统操作失败，请检查文件路径与权限后重试。';
  }
  if (/connection refused|actively refused|连接被拒绝/i.test(text)) {
    return '无法连接本地 API 服务，请确认服务已启动。';
  }
  if (/permission denied|access is denied/i.test(text)) {
    return '没有访问权限，请检查文件或目录权限后重试。';
  }
  return null;
}

export function errorMessage(error: unknown): string {
  const raw =
    error instanceof ApiError
      ? error.message
      : error instanceof Error
        ? error.message
        : String(error);
  return friendlySystemError(raw) ?? raw;
}

/** Map API failures (notably 409 confirmed protection) to actionable Chinese. */
export function safeErrorMessage(error: unknown): string {
  if (error instanceof ApiError) {
    if (error.status === 409) {
      const detail = `${error.message} ${error.detail}`;
      if (/外部修改|external|stale/i.test(detail)) {
        return '文件已被外部修改，请重新载入当前帧后再操作。';
      }
      return '目标包含已确认记录，已确认内容不会被自动改写；请确认覆盖后重试。';
    }
    if (error.status === 400) {
      return `请求参数无效：${errorMessage(error)}`;
    }
    if (error.status === 404) {
      return `目标不存在：${errorMessage(error)}`;
    }
  }
  return errorMessage(error);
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
  if (response.status === 401) {
    return new ApiError(
      401,
      '未授权（401）：API token 缺失或无效。',
      detail || bodyError || response.statusText || 'unauthorized',
      payload,
    );
  }
  const message = detail && detail !== bodyError ? `${base}：${detail}` : base;
  return new ApiError(response.status, message, detail, payload);
}

function withAuthHeader(init?: RequestInit): RequestInit | undefined {
  if (!apiToken) return init;
  const headers = new Headers(init?.headers);
  headers.set(TOKEN_HEADER, apiToken);
  return { ...init, headers };
}

async function request<T>(path: string, init?: RequestInit): Promise<T> {
  const url = path.startsWith('http') ? path : `${API_BASE}${path}`;
  const requestInit = init ? withAuthHeader(init) : withAuthHeader(undefined);
  const controller =
    typeof AbortController !== 'undefined' ? new AbortController() : null;
  const timer =
    controller !== null
      ? window.setTimeout(() => controller.abort(), REQUEST_TIMEOUT_MS)
      : null;
  const timedInit = controller
    ? { ...requestInit, signal: controller.signal }
    : requestInit;
  let response: Response;
  try {
    response = await fetch(url, timedInit);
  } catch (error) {
    if (controller?.signal.aborted) {
      throw new ApiError(
        0,
        '请求本地 API 超时，请确认服务是否响应后重试。',
        `timeout after ${REQUEST_TIMEOUT_MS}ms: ${url}`,
      );
    }
    const detail = error instanceof Error ? error.message : String(error);
    throw new ApiError(0, apiConnectionMessage(), detail);
  } finally {
    if (timer !== null) window.clearTimeout(timer);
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

export function updateDataRoot(dataRoot: string): Promise<DataRootResponse> {
  return request<DataRootResponse>(
    '/settings/data_root',
    jsonInit('POST', { data_root: dataRoot }),
  );
}

export function scanDataRoot(path?: string): Promise<DataRootScanResponse> {
  const search = new URLSearchParams();
  if (path && path.trim()) search.set('path', path.trim());
  const query = search.toString();
  return request<DataRootScanResponse>(
    `/settings/scan${query ? `?${query}` : ''}`,
  );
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
  repeat?: string;
}): Promise<FramesResponse> {
  const search = new URLSearchParams({
    subject: params.subject,
    series: params.series,
    offset: String(params.offset ?? 0),
    limit: String(params.limit ?? 5000),
  });
  if (params.status) search.set('status', params.status);
  if (params.repeat) search.set('repeat', params.repeat);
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

export function fetchSubjectTemplates(subject: string): Promise<TemplateListResponse> {
  return request<TemplateListResponse>(
    `/templates?${new URLSearchParams({ subject }).toString()}`,
  );
}

export function fetchTemplateLibrary(): Promise<TemplateLibraryResponse> {
  return request<TemplateLibraryResponse>('/template-library');
}

export function saveTemplateLibrary(
  body: TemplateLibrarySaveRequest,
): Promise<TemplateLibrarySaveResponse> {
  return request<TemplateLibrarySaveResponse>(
    '/template-library/save',
    jsonInit('POST', body),
  );
}

export function importTemplateLibrary(
  body: TemplateLibraryImportRequest,
): Promise<TemplateLibraryImportResponse> {
  return request<TemplateLibraryImportResponse>(
    '/template-library/import',
    jsonInit('POST', body),
  );
}

export function deleteTemplateLibraryEntry(
  id: string,
): Promise<TemplateLibraryDeleteResponse> {
  return request<TemplateLibraryDeleteResponse>(
    '/template-library/delete',
    jsonInit('POST', { id }),
  );
}

export function importTemplates(body: TemplateImportRequest): Promise<TemplateImportResponse> {
  return request<TemplateImportResponse>(
    '/templates/import',
    jsonInit('POST', body),
  );
}

export function deleteTemplate(body: TemplateDeleteRequest): Promise<TemplatesResponse> {
  return request<TemplatesResponse>('/templates/delete', jsonInit('POST', body));
}

export function batchApplyMeasurements(body: BatchApplyRequest): Promise<BatchApplyResponse> {
  return request<BatchApplyResponse>('/measurements/batch_apply', jsonInit('POST', body));
}

export function previewBatchApply(body: BatchPreviewRequest): Promise<BatchPreviewResponse> {
  return request<BatchPreviewResponse>(
    '/measurements/batch_preview',
    jsonInit('POST', body),
  );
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

export function fetchQc(params: QCQuery): Promise<QCResponse> {
  const search = new URLSearchParams({
    subject: params.subject,
    limit: String(params.limit ?? 1000),
  });
  if (params.series) search.set('series', params.series);
  if (params.repeat) search.set('repeat', params.repeat);
  return request<QCResponse>(`/qc?${search.toString()}`);
}

export function fetchCurves(params: {
  subject: string;
  series: string;
  repeat?: string;
}): Promise<CurvesResponse> {
  const search = new URLSearchParams({
    subject: params.subject,
    series: params.series,
  });
  if (params.repeat) search.set('repeat', params.repeat);
  return request<CurvesResponse>(`/analytics/curves?${search.toString()}`);
}

export function fetchQcSettings(subject: string): Promise<QCSettingsResponse> {
  return request<QCSettingsResponse>(
    `/qc/settings?${new URLSearchParams({ subject }).toString()}`,
  );
}

export function updateQcSettings(body: {
  subject: string;
  thresholds: Partial<QCThresholds>;
}): Promise<QCSettingsResponse> {
  return request<QCSettingsResponse>('/qc/settings', jsonInit('POST', body));
}

export function ignoreQcIssue(body: {
  subject: string;
  series: string;
  frame: string;
  vertebra: string;
  kind: string;
  note?: string;
}): Promise<QCSettingsResponse> {
  return request<QCSettingsResponse>('/qc/ignore', jsonInit('POST', body));
}

export function clearIgnoredQcIssues(body: { subject: string }): Promise<QCSettingsResponse> {
  return request<QCSettingsResponse>('/qc/ignore/clear', jsonInit('POST', body));
}

export function fetchHistoryLog(subject: string): Promise<HistoryLogResponse> {
  return request<HistoryLogResponse>(
    `/history/log?${new URLSearchParams({ subject }).toString()}`,
  );
}

export function jumpHistory(subject: string, position: number): Promise<HistoryMutationResponse> {
  return request<HistoryMutationResponse>(
    '/history/jump',
    jsonInit('POST', { subject, position }),
  );
}

export function fetchReviewQueue(params: ReviewQueueQuery): Promise<ReviewQueueResponse> {
  const search = new URLSearchParams();
  if (params.subject) search.set('subject', params.subject);
  if (params.repeat) search.set('repeat', params.repeat);
  if (params.series) search.set('series', params.series);
  if (params.kind && params.kind !== 'all') search.set('kind', params.kind);
  search.set('limit', String(params.limit ?? 500));
  if (typeof params.offset === 'number' && params.offset > 0) {
    search.set('offset', String(params.offset));
  }
  return request<ReviewQueueResponse>(`/review/queue?${search.toString()}`);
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
    allow_empty: '1',
  });
  return request<RepeatCompareResponse>(`/repeats/compare?${search.toString()}`);
}

export function fetchGuidanceSuggestion(body: {
  subject: string;
  series: string;
  frame: string;
  vertebra: Vertebra | string;
  transform: Transform;
  template_version?: number;
  template_source?: string;
}): Promise<GuidanceResponse> {
  return request<GuidanceResponse>('/guidance/suggest', jsonInit('POST', body));
}

export function fetchExportSummary(
  subject: string,
  scope?: ExportScope,
): Promise<ExportSummary> {
  const search = new URLSearchParams({ subject });
  if (scope?.series) search.set('series', scope.series);
  if (scope?.frame_start) search.set('frame_start', scope.frame_start);
  if (scope?.frame_end) search.set('frame_end', scope.frame_end);
  return request<ExportSummary>(`/export/summary?${search.toString()}`);
}

export function fetchExportHistory(
  subject?: string,
  limit = 20,
): Promise<ExportHistoryResponse> {
  const search = new URLSearchParams({ limit: String(limit) });
  if (subject) search.set('subject', subject);
  return request<ExportHistoryResponse>(`/export/history?${search.toString()}`);
}

export function fetchRepeatAggregate(subject: string): Promise<RepeatAggregateResponse> {
  const search = new URLSearchParams({ subject });
  return request<RepeatAggregateResponse>(`/repeats/aggregate?${search.toString()}`);
}

export function deleteRepeat(body: RepeatDeleteRequest): Promise<RepeatDeleteResponse> {
  return request<RepeatDeleteResponse>('/repeats/delete', jsonInit('POST', body));
}

export function fetchHistory(subject: string): Promise<HistoryResponse> {
  const search = new URLSearchParams({ subject });
  return request<HistoryResponse>(`/history?${search.toString()}`);
}

export function undoHistory(subject: string): Promise<HistoryMutationResponse> {
  return request<HistoryMutationResponse>('/history/undo', jsonInit('POST', { subject }));
}

export function redoHistory(subject: string): Promise<HistoryMutationResponse> {
  return request<HistoryMutationResponse>('/history/redo', jsonInit('POST', { subject }));
}

export function exportUrl(
  subject: string,
  format: ExportFormat,
  confirmedOnly = false,
  scope?: ExportScope,
): string {
  if (format === 'qc_report') {
    return apiUrl('/export/qc-report', { subject });
  }
  return apiUrl('/export', {
    subject,
    format,
    confirmed_only: confirmedOnly ? 1 : undefined,
    series: scope?.series,
    frame_start: scope?.frame_start,
    frame_end: scope?.frame_end,
  });
}

export function fallbackExportFilename(
  subject: string,
  format: ExportFormat,
  confirmedOnly = false,
): string {
  const safeSubject =
    subject
      .replace(/[\\/:*?"<>|\x00-\x1f]+/g, '_')
      .replace(/^[.\s]+|[.\s]+$/g, '') || 'export';
  const suffix = confirmedOnly ? '_confirmed' : '';
  if (format === 'qc_report') return `${safeSubject}_qc_report.html`;
  if (format === 'csv') return `${safeSubject}${suffix}_measurements.csv.zip`;
  if (format === 'labelme') return `${safeSubject}${suffix}_labelme.zip`;
  if (format === 'branches') return `${safeSubject}${suffix}_branches.csv.zip`;
  return `${safeSubject}${suffix}_all.zip`;
}

export async function downloadQcReport(
  subject: string,
): Promise<{ blob: Blob; filename: string }> {
  const headerUrl = buildApiUrl('/export/qc-report', { subject }, false);
  const fetchReport = async (url: string): Promise<Response> => {
    try {
      return await fetch(url, withAuthHeader(undefined));
    } catch (error) {
      const detail = error instanceof Error ? error.message : String(error);
      throw new ApiError(0, apiConnectionMessage('无法导出质控报告'), detail);
    }
  };
  let response = await fetchReport(headerUrl);
  if ((response.status === 401 || response.status === 403) && apiToken) {
    response = await fetchReport(exportUrl(subject, 'qc_report'));
  }
  if (!response.ok) throw await parseError(response);
  const disposition = response.headers.get('Content-Disposition') ?? '';
  const starMatch = /filename\*\s*=\s*(?:UTF-8'')?([^;]+)/i.exec(disposition);
  const plainMatch = /filename\s*=\s*(?:"([^"]+)"|([^;]+))/i.exec(disposition);
  const rawName = starMatch?.[1]?.trim() || plainMatch?.[1] || plainMatch?.[2]?.trim() || '';
  let headerName = '';
  if (rawName) {
    try {
      headerName = decodeURIComponent(rawName.replace(/^"|"$/g, ''));
    } catch {
      headerName = rawName.replace(/^"|"$/g, '');
    }
  }
  const filename = headerName || fallbackExportFilename(subject, 'qc_report');
  return { blob: await response.blob(), filename };
}

export async function downloadExport(
  subject: string,
  format: ExportFormat,
  confirmedOnly = false,
  scope?: ExportScope,
): Promise<{ blob: Blob; filename: string }> {
  if (format === 'qc_report') return downloadQcReport(subject);
  const exportParams = {
    subject,
    format,
    confirmed_only: confirmedOnly ? 1 : undefined,
    series: scope?.series,
    frame_start: scope?.frame_start,
    frame_end: scope?.frame_end,
  };
  const headerUrl = buildApiUrl('/export', exportParams, false);
  const fetchExport = async (url: string, init?: RequestInit): Promise<Response> => {
    try {
      return await fetch(url, init);
    } catch (error) {
      const detail = error instanceof Error ? error.message : String(error);
      throw new ApiError(0, apiConnectionMessage('无法导出结果'), detail);
    }
  };
  let response = await fetchExport(headerUrl, withAuthHeader(undefined));
  if ((response.status === 401 || response.status === 403) && apiToken) {
    // Some environments/proxies strip custom headers; the API also accepts
    // the token as a query parameter for download links.
    response = await fetchExport(
      exportUrl(subject, format, confirmedOnly, scope),
      withAuthHeader(undefined),
    );
  }
  if (!response.ok) throw await parseError(response);
  const disposition = response.headers.get('Content-Disposition') ?? '';
  const starMatch = /filename\*\s*=\s*(?:UTF-8'')?([^;]+)/i.exec(disposition);
  const plainMatch = /filename\s*=\s*(?:"([^"]+)"|([^;]+))/i.exec(disposition);
  const rawName = starMatch?.[1]?.trim() || plainMatch?.[1] || plainMatch?.[2]?.trim() || '';
  let headerName = '';
  if (rawName) {
    try {
      headerName = decodeURIComponent(rawName.replace(/^"|"$/g, ''));
    } catch {
      headerName = rawName.replace(/^"|"$/g, '');
    }
  }
  const filename =
    headerName && headerName !== `${subject}_export.zip`
      ? headerName
      : fallbackExportFilename(subject, format, confirmedOnly);
  return { blob: await response.blob(), filename };
}

/**
 * Persist the active template variant for the subject. If the sidecar is an
 * older build without this endpoint, keep the local selection (the chosen
 * version/source is still sent with every save).
 */
export async function trySelectTemplate(body: TemplateSelectRequest): Promise<boolean> {
  try {
    const response = await fetch(
      `${API_BASE}/templates/select`,
      withAuthHeader(jsonInit('POST', body)),
    );
    if (response.ok) return true;
    return false;
  } catch {
    return false;
  }
}


// ---------------------------------------------------------------------------
// Built-in agent endpoints
// ---------------------------------------------------------------------------
export function fetchAgentConfig(): Promise<AgentConfig> {
  return request<AgentConfig>('/agent/config');
}

export function updateAgentConfig(update: AgentConfigUpdate): Promise<AgentConfig> {
  return request<AgentConfig>('/agent/config', jsonInit('POST', update));
}

export function testAgentConnection(overrides: {
  base_url?: string;
  model?: string;
  api_key?: string;
}): Promise<AgentTestResult> {
  return request<AgentTestResult>('/agent/test', jsonInit('POST', overrides));
}

export function testAgentCapabilities(overrides: {
  base_url?: string;
  model?: string;
  api_key?: string;
}): Promise<AgentCapabilityTestResult> {
  return request<AgentCapabilityTestResult>(
    '/agent/test_capabilities',
    jsonInit('POST', overrides),
  );
}

export function fetchTrackPreflight(params: {
  subject: string;
  series: string;
  frame: string;
  frame_count?: number;
  repeat?: string;
}): Promise<AgentTrackPreflight> {
  const search = new URLSearchParams({
    subject: params.subject,
    series: params.series,
    frame: params.frame,
  });
  if (typeof params.frame_count === 'number' && Number.isFinite(params.frame_count)) {
    search.set('frame_count', String(params.frame_count));
  }
  if (params.repeat) search.set('repeat', params.repeat);
  return request<AgentTrackPreflight>(`/agent/track_preflight?${search.toString()}`);
}

export function fetchAgentJobs(subject: string, limit = 8): Promise<AgentJobsResponse> {
  const search = new URLSearchParams({ subject, limit: String(limit) });
  return request<AgentJobsResponse>(`/agent/jobs?${search.toString()}`);
}

export function startAgentJob(body: AgentJobRequest): Promise<AgentJobSnapshot> {
  return request<AgentJobSnapshot>('/agent/jobs', jsonInit('POST', body));
}

export function fetchAgentJob(jobId: string, after = 0): Promise<AgentJobSnapshot> {
  const search = new URLSearchParams({ after: String(after) });
  return request<AgentJobSnapshot>(`/agent/jobs/${encodeURIComponent(jobId)}?${search.toString()}`);
}

export function cancelAgentJob(jobId: string): Promise<AgentJobSnapshot> {
  return request<AgentJobSnapshot>(
    `/agent/jobs/${encodeURIComponent(jobId)}/cancel`,
    jsonInit('POST', {}),
  );
}

export function pauseAgentJob(jobId: string): Promise<AgentJobSnapshot> {
  return request<AgentJobSnapshot>(
    `/agent/jobs/${encodeURIComponent(jobId)}/pause`,
    jsonInit('POST', {}),
  );
}

export function resumeAgentJob(jobId: string): Promise<AgentJobSnapshot> {
  return request<AgentJobSnapshot>(
    `/agent/jobs/${encodeURIComponent(jobId)}/resume`,
    jsonInit('POST', {}),
  );
}

export function retryAgentJob(jobId: string): Promise<AgentJobSnapshot> {
  return request<AgentJobSnapshot>(
    `/agent/jobs/${encodeURIComponent(jobId)}/retry`,
    jsonInit('POST', {}),
  );
}

export function fetchMcpConfig(client: McpClientKind): Promise<McpConfigResponse> {
  return request<McpConfigResponse>(
    `/mcp/config?${new URLSearchParams({ client }).toString()}`,
  );
}

export function fetchBackupStatus(subject: string): Promise<BackupStatusResponse> {
  return request<BackupStatusResponse>(
    `/backup?${new URLSearchParams({ subject }).toString()}`,
  );
}

export function createBackup(subject: string): Promise<BackupCreateResponse> {
  return request<BackupCreateResponse>(
    '/backup/create',
    jsonInit('POST', { subject }),
  );
}

export function restoreBackup(
  subject: string,
  name: string,
): Promise<BackupRestoreResponse> {
  return request<BackupRestoreResponse>(
    '/backup/restore',
    jsonInit('POST', {
      subject,
      name,
      overwrite_confirmed: true,
    }),
  );
}

export function buildAgentPreviewUrl(jobId: string, version: number): string {
  return apiUrl(`/agent/jobs/${encodeURIComponent(jobId)}/preview`, { v: version });
}
