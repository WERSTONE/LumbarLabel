import { useCallback, useEffect, useMemo, useRef, useState } from 'react';
import {
  ApiError,
  batchApplyMeasurements,
  carryPreviousFrame,
  clearMissing as clearMissingApi,
  confirmMeasurements,
  createTemplate,
  deleteBranch as deleteBranchApi,
  deleteMeasurement,
  deleteRepeat as deleteRepeatApi,
  deleteTemplate as deleteTemplateApi,
  downloadExport,
  errorMessage,
  fetchBranches,
  fetchContext,
  fetchExportSummary,
  fetchFrames,
  fetchGuidanceSuggestion,
  fetchHistory,
  fetchQc,
  fetchRepeatAggregate,
  fetchRepeatCompare,
  fetchRepeats,
  fetchSeries,
  fetchSubjects,
  markMissing,
  redoHistory,
  saveBranch as saveBranchApi,
  saveMeasurement,
  trySelectTemplate,
  undoHistory,
} from '../api/client';
import {
  VERTEBRAE,
  type BranchRecord,
  type ContextResponse,
  type ExportFormat,
  type ExportSummary,
  type FrameInfo,
  type FrameStatus,
  type GuidanceResponse,
  type HistoryState,
  type Measurement,
  type MissingRecord,
  type Point,
  type QCIssue,
  type RepeatAggregateResponse,
  type RepeatCompareResponse,
  type SeriesInfo,
  type SubjectSummary,
  type TemplateVariant,
  type Transform,
  type Vertebra,
} from '../api/types';
import { buildTemplateDraftGeometry } from '../geometry';
import {
  isTemplateMismatch,
  frameDraftCounts,
  frameStats,
  normalizeBranches,
  normalizeContext,
  normalizeHistory,
  normalizeRepeatIds,
  normalizeSourcePath,
  parseTemplateSource,
  repeatScopeSuffix,
  resolveTemplateVariant,
  templateArcEndpoints,
  updateFrameStatus,
  variantLabel,
  type Candidate,
  type ImageMode,
  type LabelMode,
  type TemplateChoice,
  type TemplateDraft,
} from '../state';

export type { Candidate, LabelMode, TemplateChoice, TemplateDraft };

const LABEL_MODE_VALUES = ['full', 'compact', 'off'] as const;
const IMAGE_MODE_VALUES = [
  'enhanced',
  'denoised',
  'temporal3',
  'temporal8',
  'plain',
] as const;

function readStoredChoice<T extends string>(
  key: string,
  allowed: readonly T[],
  fallback: T,
): T {
  try {
    const value = window.localStorage.getItem(key);
    if (value && (allowed as readonly string[]).includes(value)) return value as T;
  } catch {
    // Storage can be unavailable in restricted webviews.
  }
  return fallback;
}

function readStoredFlag(key: string, fallback: boolean): boolean {
  try {
    const value = window.localStorage.getItem(key);
    if (value === '1') return true;
    if (value === '0') return false;
  } catch {
    // Storage can be unavailable in restricted webviews.
  }
  return fallback;
}
export type AppPhase = 'booting' | 'ready' | 'empty' | 'boot-error';
export type ToastTone = 'info' | 'success' | 'error';

export interface ToastState {
  id: number;
  message: string;
  tone: ToastTone;
}

function normalizeSubjects(raw: unknown): SubjectSummary[] {
  if (!Array.isArray(raw)) return [];
  const result: SubjectSummary[] = [];
  for (const item of raw) {
    if (!item || typeof item !== 'object') continue;
    const record = item as Record<string, unknown>;
    const name = typeof record.name === 'string' ? record.name : '';
    if (!name) continue;
    const series = normalizeSeriesList(record.series);
    result.push({
      name,
      path: typeof record.path === 'string' ? record.path : '',
      series,
      total_images: Number.isFinite(Number(record.total_images))
        ? Number(record.total_images)
        : series.reduce((sum, entry) => sum + entry.count, 0),
    });
  }
  return result;
}

function normalizeSeriesList(raw: unknown): SeriesInfo[] {
  if (!Array.isArray(raw)) return [];
  const result: SeriesInfo[] = [];
  for (const item of raw) {
    if (!item || typeof item !== 'object') continue;
    const record = item as Record<string, unknown>;
    const name = typeof record.name === 'string' ? record.name : '';
    if (!name) continue;
    result.push({
      name,
      kind: typeof record.kind === 'string' ? record.kind : undefined,
      count: Number.isFinite(Number(record.count)) ? Number(record.count) : 0,
      first: typeof record.first === 'string' ? record.first : undefined,
      last: typeof record.last === 'string' ? record.last : undefined,
    });
  }
  return result;
}

function normalizeFrameList(raw: unknown): FrameInfo[] {
  if (!Array.isArray(raw)) return [];
  const statuses: FrameStatus[] = ['none', 'partial', 'draft', 'confirmed'];
  const result: FrameInfo[] = [];
  for (const item of raw) {
    if (!item || typeof item !== 'object') continue;
    const record = item as Record<string, unknown>;
    const name = typeof record.name === 'string' ? record.name : '';
    if (!name) continue;
    const rawStatus = record.status;
    const status = statuses.includes(rawStatus as FrameStatus)
      ? (rawStatus as FrameStatus)
      : 'none';
    result.push({
      name,
      stem:
        typeof record.stem === 'string' && record.stem
          ? record.stem
          : name.replace(/\.[^.]+$/, ''),
      status,
      drafts: Number.isFinite(Number(record.drafts)) ? Math.max(0, Number(record.drafts)) : 0,
      ai_drafts: Number.isFinite(Number(record.ai_drafts))
        ? Math.max(0, Number(record.ai_drafts))
        : 0,
    });
  }
  return result;
}

function transformKey(
  subject: string | null,
  series: string | null,
  vertebra: Vertebra,
): string {
  return `${subject ?? ''}\u0000${series ?? ''}\u0000${vertebra}`;
}

function frameSignatureHas(
  detail: { vertebrae?: Record<string, Measurement>; missing?: Record<string, MissingRecord> } | undefined,
  vertebra: Vertebra,
): boolean {
  if (!detail) return false;
  return Boolean(detail.vertebrae?.[vertebra] || detail.missing?.[vertebra]);
}

function countOf(value: unknown): number | null {
  if (typeof value === 'number' && Number.isFinite(value)) return value;
  if (Array.isArray(value)) return value.length;
  return null;
}

function candidateGuidanceKey(candidate: Candidate): string {
  const t = candidate.transform;
  return [
    candidate.vertebra,
    candidate.stage,
    candidate.template.version,
    candidate.template.source_image,
    t.cx.toFixed(3),
    t.cy.toFixed(3),
    t.lam.toFixed(4),
    t.phi_deg.toFixed(3),
  ].join('|');
}

export function useAppState() {
  const [subjects, setSubjects] = useState<SubjectSummary[]>([]);
  const [subject, setSubject] = useState<string | null>(null);
  const [seriesList, setSeriesList] = useState<SeriesInfo[]>([]);
  const [series, setSeries] = useState<string | null>(null);
  const [frames, setFrames] = useState<FrameInfo[]>([]);
  const [frame, setFrame] = useState<string | null>(null);
  const [context, setContext] = useState<ContextResponse | null>(null);
  const [phase, setPhase] = useState<AppPhase>('booting');
  const [bootError, setBootError] = useState<string | null>(null);
  const [bootErrorStatus, setBootErrorStatus] = useState<number | null>(null);
  const [loadingSubjects, setLoadingSubjects] = useState(false);
  const [framesLoading, setFramesLoading] = useState(false);
  const [framesError, setFramesError] = useState<string | null>(null);
  const [contextLoading, setContextLoading] = useState(false);
  const [contextError, setContextError] = useState<string | null>(null);
  const [vertebra, setVertebra] = useState<Vertebra>('L3');
  const [selected, setSelected] = useState<Vertebra | null>(null);
  const [candidate, setCandidate] = useState<Candidate | null>(null);
  const [invert, setInvert] = useState(() =>
    readStoredFlag('lumbarlabel.invert', false),
  );
  const [overlay, setOverlay] = useState(() =>
    readStoredFlag('lumbarlabel.overlay', true),
  );
  const [crosshair, setCrosshair] = useState(() =>
    readStoredFlag('lumbarlabel.crosshair', false),
  );
  const [labelMode, setLabelMode] = useState<LabelMode>(() =>
    readStoredChoice('lumbarlabel.labelMode', LABEL_MODE_VALUES, 'compact'),
  );
  const [imageMode, setImageMode] = useState<ImageMode>(() =>
    readStoredChoice('lumbarlabel.imageMode', IMAGE_MODE_VALUES, 'enhanced'),
  );
  const [onionSkin, setOnionSkin] = useState(() =>
    readStoredFlag('lumbarlabel.onionSkin', false),
  );
  const [guidance, setGuidance] = useState<
    (GuidanceResponse['suggestion'] & { key: string }) | null
  >(null);
  const [history, setHistory] = useState<HistoryState>({});
  const [templateChoices, setTemplateChoices] = useState<
    Partial<Record<Vertebra, TemplateChoice>>
  >({});
  const [toast, setToast] = useState<ToastState | null>(null);
  const [busy, setBusy] = useState<string | null>(null);
  const [imageNonce, setImageNonce] = useState(0);
  const [templateDraft, setTemplateDraft] = useState<TemplateDraft | null>(null);
  const [activeRepeat, setActiveRepeat] = useState<string | null>(null);
  const [repeatIds, setRepeatIds] = useState<string[]>([]);
  const [branches, setBranches] = useState<BranchRecord[]>([]);

  // Refs mirror state for async actions and request guards.
  const subjectRef = useRef<string | null>(subject);
  const seriesRef = useRef<string | null>(series);
  const frameRef = useRef<string | null>(frame);
  const framesRef = useRef<FrameInfo[]>(frames);
  const contextRef = useRef<ContextResponse | null>(context);
  const selectedRef = useRef<Vertebra | null>(selected);
  const vertebraRef = useRef<Vertebra>(vertebra);
  const candidateRef = useRef<Candidate | null>(candidate);
  const templateChoicesRef = useRef(templateChoices);
  const busyRef = useRef<string | null>(busy);
  const rootTokenRef = useRef(0);
  const subjectTokenRef = useRef(0);
  const framesTokenRef = useRef(0);
  const contextTokenRef = useRef(0);
  const toastIdRef = useRef(0);
  const lastTransformsRef = useRef<Map<string, Transform>>(new Map());
  const templateDraftRef = useRef<TemplateDraft | null>(templateDraft);
  const activeRepeatRef = useRef<string | null>(activeRepeat);
  const repeatIdsRef = useRef<string[]>(repeatIds);
  const branchesRef = useRef<BranchRecord[]>(branches);
  const guidanceRef = useRef<typeof guidance>(guidance);

  subjectRef.current = subject;
  seriesRef.current = series;
  frameRef.current = frame;
  framesRef.current = frames;
  contextRef.current = context;
  selectedRef.current = selected;
  vertebraRef.current = vertebra;
  candidateRef.current = candidate;
  templateChoicesRef.current = templateChoices;
  busyRef.current = busy;
  templateDraftRef.current = templateDraft;
  activeRepeatRef.current = activeRepeat;
  repeatIdsRef.current = repeatIds;
  branchesRef.current = branches;
  guidanceRef.current = guidance;

  useEffect(() => {
    try {
      window.localStorage.setItem('lumbarlabel.invert', invert ? '1' : '0');
      window.localStorage.setItem('lumbarlabel.overlay', overlay ? '1' : '0');
      window.localStorage.setItem('lumbarlabel.crosshair', crosshair ? '1' : '0');
      window.localStorage.setItem('lumbarlabel.labelMode', labelMode);
      window.localStorage.setItem('lumbarlabel.imageMode', imageMode);
      window.localStorage.setItem('lumbarlabel.onionSkin', onionSkin ? '1' : '0');
    } catch {
      // Storage can be unavailable in restricted webviews; display still works.
    }
  }, [invert, overlay, crosshair, labelMode, imageMode, onionSkin]);

  const showToast = useCallback((message: string, tone: ToastTone = 'info') => {
    const id = toastIdRef.current + 1;
    toastIdRef.current = id;
    setToast({ id, message, tone });
  }, []);

  const dismissToast = useCallback((id: number) => {
    setToast((previous) => (previous && previous.id === id ? null : previous));
  }, []);

  const beginBusy = useCallback((label: string): boolean => {
    if (busyRef.current) return false;
    busyRef.current = label;
    setBusy(label);
    return true;
  }, []);

  const endBusy = useCallback(() => {
    busyRef.current = null;
    setBusy(null);
  }, []);

  const rememberTransform = useCallback(
    (subjectName: string, seriesName: string, level: Vertebra, transform: Transform) => {
      lastTransformsRef.current.set(transformKey(subjectName, seriesName, level), {
        ...transform,
      });
    },
    [],
  );

  const applyCandidate = useCallback((next: Candidate | null) => {
    candidateRef.current = next;
    setCandidate(next);
  }, []);

  const applyTemplateDraft = useCallback((next: TemplateDraft | null) => {
    templateDraftRef.current = next;
    setTemplateDraft(next);
  }, []);

  const setRepeatState = useCallback((next: string | null) => {
    activeRepeatRef.current = next;
    setActiveRepeat(next);
  }, []);

  const setRepeatIdsBoth = useCallback((ids: string[]) => {
    repeatIdsRef.current = ids;
    setRepeatIds(ids);
  }, []);

  const applyBranches = useCallback((raw: unknown) => {
    setBranches(normalizeBranches(raw));
  }, []);

  const applyHistory = useCallback((raw: unknown) => {
    setHistory(normalizeHistory(raw));
  }, []);

  const setSelection = useCallback((value: Vertebra | null) => {
    selectedRef.current = value;
    setSelected(value);
  }, []);

  const setActiveVertebra = useCallback((value: Vertebra) => {
    vertebraRef.current = value;
    setVertebra(value);
  }, []);

  const clearSelection = useCallback(() => {
    setSelection(null);
  }, [setSelection]);

  const loadContextFor = useCallback(
    async (
      subjectName: string,
      seriesName: string,
      frameName: string,
      options?: { preserveSelection?: boolean; repeat?: string | null },
    ): Promise<ContextResponse | null> => {
      const token = contextTokenRef.current + 1;
      contextTokenRef.current = token;
      const repeat =
        options && 'repeat' in options ? options.repeat : activeRepeatRef.current;
      setContextLoading(true);
      setContextError(null);
      try {
        const raw = await fetchContext({
          subject: subjectName,
          series: seriesName,
          frame: frameName,
          repeat: repeat || undefined,
        });
        if (token !== contextTokenRef.current) return null;
        const normalized = normalizeContext(raw);
        contextRef.current = normalized;
        setContext(normalized);
        setContextLoading(false);
        const normalizedRepeatIds = normalizeRepeatIds(normalized.repeat_ids);
        if (repeat && !normalizedRepeatIds.includes(repeat)) {
          normalizedRepeatIds.push(repeat);
        }
        setRepeatIdsBoth(normalizedRepeatIds);
        applyBranches(normalized.branches ?? []);
        applyHistory(normalized.history);
        setFrames((previous) =>
          updateFrameStatus(
            previous,
            frameName,
            normalized.frame_status,
            frameDraftCounts(normalized.frame_detail),
          ),
        );
        if (!options?.preserveSelection) {
          selectedRef.current = null;
          setSelected(null);
        } else {
          const currentSelected = selectedRef.current;
          if (
            currentSelected &&
            !frameSignatureHas(normalized.frame_detail, currentSelected)
          ) {
            selectedRef.current = null;
            setSelected(null);
          }
        }
        return normalized;
      } catch (error) {
        if (token !== contextTokenRef.current) return null;
        setContextLoading(false);
        setContextError(errorMessage(error));
        return null;
      }
    },
    [applyBranches, applyHistory, setRepeatIdsBoth],
  );

  const clearOpenFrame = useCallback(() => {
    frameRef.current = null;
    setFrame(null);
    contextRef.current = null;
    setContext(null);
    setContextError(null);
    setContextLoading(false);
    selectedRef.current = null;
    setSelected(null);
  }, []);

  const loadFramesFor = useCallback(
    async (subjectName: string, seriesName: string): Promise<void> => {
      const token = framesTokenRef.current + 1;
      framesTokenRef.current = token;
      contextTokenRef.current += 1;
      setFramesLoading(true);
      setFramesError(null);
      framesRef.current = [];
      setFrames([]);
      clearOpenFrame();
      applyCandidate(null);
      applyTemplateDraft(null);
      setRepeatState(null);
      setRepeatIdsBoth([]);
      setBranches([]);
      try {
        const response = await fetchFrames({
          subject: subjectName,
          series: seriesName,
          offset: 0,
          limit: 5000,
          repeat: activeRepeatRef.current ?? undefined,
        });
        if (token !== framesTokenRef.current) return;
        const list = normalizeFrameList(response.frames);
        framesRef.current = list;
        setFrames(list);
        setFramesLoading(false);
        if (list.length === 0) return;
        const first = list[0].name;
        frameRef.current = first;
        setFrame(first);
        await loadContextFor(subjectName, seriesName, first);
      } catch (error) {
        if (token !== framesTokenRef.current) return;
        setFramesLoading(false);
        setFramesError(errorMessage(error));
      }
    },
    [applyBranches, applyCandidate, applyTemplateDraft, clearOpenFrame, loadContextFor, setRepeatIdsBoth, setRepeatState],
  );

  const openSubject = useCallback(
    async (name: string): Promise<void> => {
      const token = subjectTokenRef.current + 1;
      subjectTokenRef.current = token;
      framesTokenRef.current += 1;
      contextTokenRef.current += 1;
      subjectRef.current = name;
      setSubject(name);
      setSeriesList([]);
      seriesRef.current = null;
      setSeries(null);
      framesRef.current = [];
      setFrames([]);
      clearOpenFrame();
      applyCandidate(null);
      setFramesError(null);
      setTemplateChoices({});
      templateChoicesRef.current = {};
      applyHistory({});
      setFramesLoading(true);
      try {
        const response = await fetchSeries(name);
        if (token !== subjectTokenRef.current) return;
        const list = normalizeSeriesList(response.series);
        setSeriesList(list);
        if (list.length === 0) {
          setFramesLoading(false);
          return;
        }
        const firstSeries = list[0].name;
        seriesRef.current = firstSeries;
        setSeries(firstSeries);
        await loadFramesFor(name, firstSeries);
      } catch (error) {
        if (token !== subjectTokenRef.current) return;
        setFramesLoading(false);
        setFramesError(errorMessage(error));
      }
    },
    [applyCandidate, applyHistory, clearOpenFrame, loadFramesFor],
  );

  const initialize = useCallback(async (): Promise<void> => {
    const token = rootTokenRef.current + 1;
    rootTokenRef.current = token;
    setPhase('booting');
    setBootError(null);
    setBootErrorStatus(null);
    setLoadingSubjects(true);
    setFramesError(null);
    setContextError(null);
    try {
      // The Tauri shell shows the window immediately while the Python
      // sidecar is still starting. Retry transient connection failures for a
      // few seconds before surfacing the boot-error screen.
      const retryDelays = [350, 500, 700, 900, 1200, 1500, 2000, 2500, 3000, 3000, 3000];
      let response: Awaited<ReturnType<typeof fetchSubjects>> | null = null;
      let lastError: unknown = null;
      for (let attempt = 0; attempt <= retryDelays.length; attempt += 1) {
        try {
          response = await fetchSubjects();
          break;
        } catch (error) {
          lastError = error;
          const retryable = error instanceof ApiError && error.status === 0;
          if (!retryable || attempt === retryDelays.length) throw error;
          await new Promise((resolve) => setTimeout(resolve, retryDelays[attempt]));
          if (token !== rootTokenRef.current) return;
        }
      }
      if (!response) throw lastError ?? new Error('无法连接本地 API 服务');
      if (token !== rootTokenRef.current) return;
      const list = normalizeSubjects(response.subjects);
      setSubjects(list);
      if (list.length === 0) {
        subjectRef.current = null;
        setSubject(null);
        setSeriesList([]);
        seriesRef.current = null;
        setSeries(null);
        framesRef.current = [];
        setFrames([]);
        clearOpenFrame();
        applyCandidate(null);
        setPhase('empty');
        return;
      }
      const preferred =
        subjectRef.current && list.some((item) => item.name === subjectRef.current)
          ? subjectRef.current
          : list[0].name;
      setPhase('ready');
      await openSubject(preferred);
    } catch (error) {
      if (token !== rootTokenRef.current) return;
      setBootError(errorMessage(error));
      setBootErrorStatus(error instanceof ApiError ? error.status : null);
      setPhase('boot-error');
    } finally {
      if (token === rootTokenRef.current) setLoadingSubjects(false);
    }
  }, [applyCandidate, clearOpenFrame, openSubject]);

  useEffect(() => {
    void initialize();
  }, [initialize]);

  const stepFrameInternal = useCallback(
    async (delta: number): Promise<boolean> => {
      const subjectName = subjectRef.current;
      const seriesName = seriesRef.current;
      const currentFrame = frameRef.current;
      const currentFrames = framesRef.current;
      if (!subjectName || !seriesName || !currentFrame) return false;
      const index = currentFrames.findIndex((item) => item.name === currentFrame);
      if (index < 0) return false;
      const nextIndex = index + delta;
      if (nextIndex < 0 || nextIndex >= currentFrames.length) return false;
      const nextFrame = currentFrames[nextIndex].name;
      frameRef.current = nextFrame;
      setFrame(nextFrame);
      contextRef.current = null;
      setContext(null);
      setContextError(null);
      const loaded = await loadContextFor(subjectName, seriesName, nextFrame);
      return Boolean(loaded);
    },
    [loadContextFor],
  );

  const openSeriesFrame = useCallback(
    async (seriesName: string, frameName: string): Promise<ContextResponse | null> => {
      const subjectName = subjectRef.current;
      if (!subjectName) return null;
      const seriesChanged = seriesName !== seriesRef.current;
      framesTokenRef.current += 1;
      contextTokenRef.current += 1;
      applyCandidate(null);
      applyTemplateDraft(null);
      setRepeatState(null);
      setContextError(null);
      if (seriesChanged) {
        const token = framesTokenRef.current;
        seriesRef.current = seriesName;
        setSeries(seriesName);
        frameRef.current = null;
        setFrame(null);
        contextRef.current = null;
        setContext(null);
        selectedRef.current = null;
        setSelected(null);
        setContextLoading(false);
        framesRef.current = [];
        setFrames([]);
        setFramesLoading(true);
        setFramesError(null);
        try {
          const response = await fetchFrames({
            subject: subjectName,
            series: seriesName,
            offset: 0,
            limit: 5000,
            repeat: activeRepeatRef.current ?? undefined,
          });
          if (token !== framesTokenRef.current) return null;
          const list = normalizeFrameList(response.frames);
          framesRef.current = list;
          setFrames(list);
          setFramesLoading(false);
          if (!list.some((item) => item.name === frameName)) return null;
          frameRef.current = frameName;
          setFrame(frameName);
          return await loadContextFor(subjectName, seriesName, frameName, {
            repeat: null,
            preserveSelection: false,
          });
        } catch (error) {
          if (token !== framesTokenRef.current) return null;
          setFramesLoading(false);
          setFramesError(errorMessage(error));
          return null;
        }
      }
      const currentFrames = framesRef.current;
      const exists =
        currentFrames.length === 0 ||
        currentFrames.some((item) => item.name === frameName || item.stem === frameName);
      if (!exists) return null;
      frameRef.current = frameName;
      setFrame(frameName);
      contextRef.current = null;
      setContext(null);
      setContextLoading(false);
      selectedRef.current = null;
      setSelected(null);
      return await loadContextFor(subjectName, seriesName, frameName, {
        repeat: null,
        preserveSelection: false,
      });
    },
    [
      applyCandidate,
      applyTemplateDraft,
      loadContextFor,
      setRepeatState,
    ],
  );

  const selectSubject = useCallback(
    (name: string) => {
      if (name === subjectRef.current) return;
      if (candidateRef.current) {
        showToast('请先确认或按 Esc 取消当前操作，再切换对象', 'error');
        return;
      }
      if (templateDraftRef.current) {
        showToast('请先保存或取消模板编辑，再切换对象', 'error');
        return;
      }
      if (busyRef.current) return;
      void openSubject(name);
    },
    [openSubject, showToast],
  );

  const selectSeries = useCallback(
    (name: string) => {
      if (name === seriesRef.current) return;
      const subjectName = subjectRef.current;
      if (!subjectName) return;
      if (candidateRef.current) {
        showToast('请先确认或按 Esc 取消当前操作，再切换序列', 'error');
        return;
      }
      if (templateDraftRef.current) {
        showToast('请先保存或取消模板编辑，再切换序列', 'error');
        return;
      }
      if (busyRef.current) return;
      seriesRef.current = name;
      setSeries(name);
      void loadFramesFor(subjectName, name);
    },
    [loadFramesFor, showToast],
  );

  const selectFrame = useCallback(
    (name: string) => {
      const subjectName = subjectRef.current;
      const seriesName = seriesRef.current;
      if (!subjectName || !seriesName) return;
      if (candidateRef.current) {
        showToast('请先确认或按 Esc 取消当前操作，再切换帧', 'error');
        return;
      }
      if (templateDraftRef.current) {
        showToast('请先保存或取消模板编辑，再切换帧', 'error');
        return;
      }
      if (busyRef.current) return;
      if (name === frameRef.current) return;
      frameRef.current = name;
      setFrame(name);
      contextRef.current = null;
      setContext(null);
      selectedRef.current = null;
      setSelected(null);
      setContextError(null);
      void loadContextFor(subjectName, seriesName, name);
    },
    [loadContextFor, showToast],
  );

  const navigateFrame = useCallback(
    (delta: number) => {
      if (candidateRef.current) {
        showToast('请先确认或按 Esc 取消当前操作，再切换帧', 'error');
        return;
      }
      if (templateDraftRef.current) {
        showToast('请先保存或取消模板编辑，再切换帧', 'error');
        return;
      }
      if (busyRef.current) return;
      void stepFrameInternal(delta);
    },
    [showToast, stepFrameInternal],
  );

  const retryFrames = useCallback(() => {
    const subjectName = subjectRef.current;
    const seriesName = seriesRef.current;
    if (subjectName && seriesName) void loadFramesFor(subjectName, seriesName);
    else void initialize();
  }, [initialize, loadFramesFor]);

  const retryContext = useCallback(() => {
    const subjectName = subjectRef.current;
    const seriesName = seriesRef.current;
    const currentFrame = frameRef.current;
    if (!subjectName || !seriesName || !currentFrame) return;
    void loadContextFor(subjectName, seriesName, currentFrame, {
      preserveSelection: true,
    });
  }, [loadContextFor]);

  const selectVertebra = useCallback(
    (next: Vertebra) => {
      const cand = candidateRef.current;
      if (cand) {
        if (cand.vertebra !== next) {
          showToast('请先确认或按 Esc 取消当前操作，再切换椎体', 'error');
        }
        return;
      }
      if (templateDraftRef.current) {
        if (templateDraftRef.current.vertebra !== next) {
          showToast('请先保存或取消模板编辑，再切换椎体', 'error');
        }
        return;
      }
      setActiveVertebra(next);
      const ctxData = contextRef.current;
      if (ctxData && frameSignatureHas(ctxData.frame_detail, next)) {
        setSelection(next);
      }
    },
    [setActiveVertebra, setSelection, showToast],
  );

  const selectMeasurement = useCallback(
    (next: Vertebra) => {
      if (candidateRef.current) {
        showToast('请先确认或按 Esc 取消当前操作，再切换选择', 'error');
        return;
      }
      if (templateDraftRef.current) {
        showToast('请先保存或取消模板编辑，再切换选择', 'error');
        return;
      }
      setActiveVertebra(next);
      setSelection(next);
    },
    [setActiveVertebra, setSelection, showToast],
  );

  const selectTemplateVariant = useCallback(
    (variant: TemplateVariant) => {
      const level = vertebraRef.current;
      const choice: TemplateChoice = {
        source_image: variant.source_image,
        version: variant.version,
      };
      templateChoicesRef.current = {
        ...templateChoicesRef.current,
        [level]: choice,
      };
      setTemplateChoices((previous) => ({ ...previous, [level]: choice }));
      const subjectName = subjectRef.current;
      const seriesName = seriesRef.current;
      if (subjectName && seriesName) {
        void trySelectTemplate({
          subject: subjectName,
          series: seriesName,
          frame: frameRef.current ?? undefined,
          vertebra: level,
          template_version: variant.version,
          template_source: variant.source_image,
        });
      }
      showToast(`已选择 ${level} 模板：${variantLabel(variant)}`, 'info');
    },
    [showToast],
  );

  const enterPlacement = useCallback(() => {
    if (busyRef.current) return;
    const ctxData = contextRef.current;
    if (!ctxData || !frameRef.current) {
      showToast('请先选择一帧', 'info');
      return;
    }
    if (candidateRef.current) return;
    if (templateDraftRef.current) {
      showToast('请先保存或取消模板编辑，再放置模板', 'error');
      return;
    }
    const level = vertebraRef.current;
    const variants = ctxData.templates?.[level] ?? [];
    const template = resolveTemplateVariant(variants, templateChoicesRef.current[level]);
    if (!template) {
      showToast(`${level} 还没有模板，无法放置`, 'error');
      return;
    }
    const width = ctxData.frame_detail?.width || ctxData.image_size?.[0] || 0;
    const height = ctxData.frame_detail?.height || ctxData.image_size?.[1] || 0;
    const remembered = lastTransformsRef.current.get(
      transformKey(subjectRef.current, seriesRef.current, level),
    );
    const transform: Transform = remembered
      ? { ...remembered }
      : { cx: width / 2, cy: height / 2, lam: 1, phi_deg: 0 };
    applyCandidate({
      vertebra: level,
      template,
      transform,
      sign: template.sign ?? template.endplate?.sign ?? 1,
      stage: 'place',
      editing: false,
    });
  }, [applyCandidate, showToast]);

  const editSelected = useCallback(
    (explicitVertebra?: Vertebra) => {
      if (busyRef.current) return;
      const ctxData = contextRef.current;
      if (!ctxData || !frameRef.current) return;
      if (candidateRef.current) return;
      if (templateDraftRef.current) {
        showToast('请先保存或取消模板编辑，再编辑标注', 'error');
        return;
      }
      const level = explicitVertebra ?? selectedRef.current;
      if (!level) {
        showToast('请先在表格或画布上选择一个已标注椎体', 'info');
        return;
      }
      const measurement = ctxData.frame_detail?.vertebrae?.[level];
      if (!measurement) {
        if (ctxData.frame_detail?.missing?.[level]) {
          showToast('该椎体已标记缺失；请先清除缺失再标注', 'info');
        } else {
          showToast('当前帧没有该椎体的标注', 'info');
        }
        return;
      }
      const variants = ctxData.templates?.[level] ?? [];
      const version = measurement.template_version ?? 1;
      const source = normalizeSourcePath(measurement.template_source);
      let template =
        variants.find(
          (item) =>
            item.version === version &&
            (!source || normalizeSourcePath(item.source_image) === source),
        ) ?? null;
      let fallback = false;
      if (!template) {
        template =
          variants.find((item) => item.version === version) ??
          resolveTemplateVariant(variants, templateChoicesRef.current[level]);
        fallback = Boolean(template);
      }
      if (!template) {
        showToast('缺少对应模板，无法重新编辑', 'error');
        return;
      }
      const transform: Transform = measurement.transform
        ? { ...measurement.transform }
        : {
            cx: measurement.centroid[0],
            cy: measurement.centroid[1],
            lam: 1,
            phi_deg: 0,
          };
      setActiveVertebra(level);
      setSelection(level);
      applyCandidate({
        vertebra: level,
        template,
        transform,
        sign: measurement.sign,
        stage: 'transform',
        editing: true,
      });
      if (fallback) showToast('原模板版本不可用，将使用当前模板', 'info');
    },
    [applyCandidate, setActiveVertebra, setSelection, showToast],
  );

  const cancelCandidate = useCallback(
    (announce = true) => {
      if (!candidateRef.current) return;
      applyCandidate(null);
      if (announce) showToast('已取消当前放置/调整', 'info');
    },
    [applyCandidate, showToast],
  );

  const mutateDraft = useCallback(
    (updater: (draft: TemplateDraft) => TemplateDraft | null) => {
      const current = templateDraftRef.current;
      if (!current) return null;
      const copy: TemplateDraft = {
        ...current,
        contour: current.contour.map((point): Point => [point[0], point[1]]),
      };
      const next = updater(copy);
      if (next) {
        templateDraftRef.current = next;
        setTemplateDraft(next);
      }
      return next;
    },
    [],
  );

  const beginEditDraft = useCallback(
    (variant: TemplateVariant, level: Vertebra, sourceImage: string) => {
      const endpoints = templateArcEndpoints(variant);
      const contour = variant.contour.map((point): Point => [point[0], point[1]]);
      const draft: TemplateDraft = {
        vertebra: level,
        sourceImage,
        contour,
        closed: contour.length >= 3,
        arcStart: endpoints?.start ?? null,
        arcEnd: endpoints?.end ?? null,
        arcLong: endpoints?.long ?? false,
        sign: variant.sign ?? variant.endplate?.sign ?? 1,
        stage: endpoints ? 'ready' : 'endplate',
        editingSource: variant.source_image,
      };
      setActiveVertebra(level);
      setSelection(null);
      applyTemplateDraft(draft);
      showToast(
        `编辑 ${level} 模板：${variantLabel(variant)} · 拖顶点 / Tab 切换弧段 / F 反转 / 回车保存`,
        'info',
      );
    },
    [applyTemplateDraft, setActiveVertebra, setSelection, showToast],
  );

  const startNewTemplate = useCallback(
    (explicitVertebra?: Vertebra) => {
      if (busyRef.current) return;
      if (candidateRef.current) {
        showToast('请先完成或取消当前放置，再创建模板', 'error');
        return;
      }
      if (templateDraftRef.current) return;
      const subjectName = subjectRef.current;
      const seriesName = seriesRef.current;
      const frameName = frameRef.current;
      if (!subjectName || !seriesName || !frameName || !contextRef.current) {
        showToast('请先选择一帧', 'info');
        return;
      }
      const level = explicitVertebra ?? vertebraRef.current;
      setActiveVertebra(level);
      setSelection(null);
      applyTemplateDraft({
        vertebra: level,
        sourceImage: `${seriesName}/${frameName}`,
        contour: [],
        closed: false,
        arcStart: null,
        arcEnd: null,
        arcLong: false,
        sign: 1,
        stage: 'contour',
        editingSource: null,
      });
      showToast(`新建 ${level} 模板：点击图像逐点绘制轮廓，点击起点/双击/回车闭合`, 'info');
    },
    [applyTemplateDraft, setActiveVertebra, setSelection, showToast],
  );

  const editActiveTemplate = useCallback(
    async (explicitVertebra?: Vertebra): Promise<void> => {
      if (busyRef.current || candidateRef.current || templateDraftRef.current) return;
      const level = explicitVertebra ?? vertebraRef.current;
      const ctxData = contextRef.current;
      if (!ctxData) return;
      const variants = ctxData.templates?.[level] ?? [];
      const template = resolveTemplateVariant(variants, templateChoicesRef.current[level]);
      if (!template) {
        showToast(`${level} 还没有可编辑的模板`, 'info');
        return;
      }
      const parsed = parseTemplateSource(template.source_image);
      const targetSeries = parsed.series ?? seriesRef.current;
      const targetFrame = parsed.frame;
      if (!subjectRef.current || !targetSeries || !targetFrame) {
        showToast('模板来源图像信息不完整，无法编辑', 'error');
        return;
      }
      if (!beginBusy('template-edit')) return;
      try {
        const sameFrame =
          seriesRef.current === targetSeries &&
          frameRef.current === targetFrame &&
          Boolean(contextRef.current);
        let loaded: ContextResponse | null = contextRef.current;
        if (!sameFrame) {
          loaded = await openSeriesFrame(targetSeries, targetFrame);
        }
        if (!loaded) {
          showToast(`无法打开模板来源帧：${targetFrame}`, 'error');
          return;
        }
        const sourceImage = `${targetSeries}/${targetFrame}`;
        beginEditDraft(template, level, sourceImage);
      } finally {
        endBusy();
      }
    },
    [
      beginBusy,
      beginEditDraft,
      endBusy,
      openSeriesFrame,
      showToast,
    ],
  );

  const addDraftPoint = useCallback(
    (point: Point) => {
      mutateDraft((draft) => {
        if (draft.stage !== 'contour' || draft.closed) return null;
        draft.contour.push([point[0], point[1]]);
        return draft;
      });
    },
    [mutateDraft],
  );

  const popDraftPoint = useCallback(() => {
    const next = mutateDraft((draft) => {
      if (draft.stage !== 'contour' || draft.closed || draft.contour.length === 0) {
        return null;
      }
      draft.contour.pop();
      return draft;
    });
    return Boolean(next);
  }, [mutateDraft]);

  const closeDraftContour = useCallback(() => {
    const current = templateDraftRef.current;
    if (!current || current.stage !== 'contour' || current.closed) return;
    let contour = current.contour.map((point): Point => [point[0], point[1]]);
    while (
      contour.length >= 2 &&
      Math.hypot(
        contour[contour.length - 1][0] - contour[contour.length - 2][0],
        contour[contour.length - 1][1] - contour[contour.length - 2][1],
      ) < 2
    ) {
      contour.pop();
    }
    if (contour.length < 3) {
      showToast('轮廓至少需要 3 个顶点', 'info');
      return;
    }
    const next: TemplateDraft = {
      ...current,
      contour,
      closed: true,
      stage: 'endplate',
      arcStart: null,
      arcEnd: null,
    };
    templateDraftRef.current = next;
    setTemplateDraft(next);
  }, [showToast]);

  const dragDraftVertex = useCallback(
    (index: number, point: Point) => {
      mutateDraft((draft) => {
        if (!draft.closed || draft.stage === 'contour') return null;
        if (index < 0 || index >= draft.contour.length) return null;
        draft.contour[index] = [point[0], point[1]];
        return draft;
      });
    },
    [mutateDraft],
  );

  const insertDraftVertex = useCallback(
    (edgeIndex: number, point: Point) => {
      mutateDraft((draft) => {
        if (!draft.closed || draft.stage === 'contour') return null;
        const count = draft.contour.length;
        if (edgeIndex < 0 || edgeIndex >= count) return null;
        const insertAt = edgeIndex + 1;
        draft.contour.splice(insertAt, 0, [point[0], point[1]]);
        if (draft.arcStart !== null && draft.arcStart >= insertAt) draft.arcStart += 1;
        if (draft.arcEnd !== null && draft.arcEnd >= insertAt) draft.arcEnd += 1;
        return draft;
      });
    },
    [mutateDraft],
  );

  const deleteDraftVertex = useCallback(
    (index: number) => {
      mutateDraft((draft) => {
        if (!draft.closed || draft.stage === 'contour') return null;
        if (draft.contour.length <= 3) {
          showToast('轮廓至少保留 3 个顶点', 'info');
          return null;
        }
        if (index < 0 || index >= draft.contour.length) return null;
        draft.contour.splice(index, 1);
        const adjust = (value: number | null): number | null => {
          if (value === null) return null;
          if (value === index) return null;
          return value > index ? value - 1 : value;
        };
        draft.arcStart = adjust(draft.arcStart);
        draft.arcEnd = adjust(draft.arcEnd);
        if (
          draft.arcStart === null ||
          draft.arcEnd === null ||
          draft.arcStart === draft.arcEnd
        ) {
          draft.arcStart = null;
          draft.arcEnd = null;
          draft.stage = 'endplate';
        }
        return draft;
      });
    },
    [mutateDraft, showToast],
  );

  const pickDraftArcVertex = useCallback(
    (index: number) => {
      mutateDraft((draft) => {
        if (!draft.closed || draft.stage !== 'endplate') return null;
        if (index < 0 || index >= draft.contour.length) return null;
        if (draft.arcStart === null) {
          draft.arcStart = index;
          draft.arcEnd = null;
          draft.arcLong = false;
        } else if (index !== draft.arcStart) {
          draft.arcEnd = index;
          draft.arcLong = false;
          draft.stage = 'ready';
        }
        return draft;
      });
    },
    [mutateDraft],
  );

  const toggleDraftArcLong = useCallback(() => {
    mutateDraft((draft) => {
      if (draft.arcStart === null || draft.arcEnd === null || draft.arcStart === draft.arcEnd) {
        return null;
      }
      draft.arcLong = !draft.arcLong;
      return draft;
    });
  }, [mutateDraft]);

  const rewindDraftToEndplate = useCallback(() => {
    mutateDraft((draft) => {
      if (!draft.closed) return null;
      draft.arcStart = null;
      draft.arcEnd = null;
      draft.arcLong = false;
      draft.stage = 'endplate';
      return draft;
    });
  }, [mutateDraft]);

  const cancelTemplateDraft = useCallback(
    (announce = true) => {
      if (!templateDraftRef.current) return;
      applyTemplateDraft(null);
      if (announce) showToast('已取消模板编辑', 'info');
    },
    [applyTemplateDraft, showToast],
  );

  const saveTemplateDraft = useCallback(async (): Promise<void> => {
    const draft = templateDraftRef.current;
    const subjectName = subjectRef.current;
    const seriesName = seriesRef.current;
    const frameName = frameRef.current;
    if (!draft) return;
    if (
      !draft.closed ||
      draft.stage !== 'ready' ||
      draft.contour.length < 3 ||
      draft.arcStart === null ||
      draft.arcEnd === null ||
      draft.arcStart === draft.arcEnd
    ) {
      showToast('请先完成轮廓与上终板端点选择', 'info');
      return;
    }
    if (!subjectName || !seriesName || !frameName) return;
    if (!beginBusy('template-save')) return;
    try {
      const response = await createTemplate({
        subject: subjectName,
        series: seriesName,
        frame: frameName,
        vertebra: draft.vertebra,
        contour: draft.contour.map((point): Point => [point[0], point[1]]),
        arc_indices: [draft.arcStart, draft.arcEnd],
        long_arc: draft.arcLong,
        sign: draft.sign,
      });
      const savedTemplate = response.template;
      const choice: TemplateChoice = {
        source_image: savedTemplate.source_image,
        version: savedTemplate.version,
      };
      templateChoicesRef.current = {
        ...templateChoicesRef.current,
        [draft.vertebra]: choice,
      };
      setTemplateChoices((previous) => ({ ...previous, [draft.vertebra]: choice }));
      applyTemplateDraft(null);
      setActiveVertebra(draft.vertebra);
      setSelection(draft.vertebra);
      const reloaded = await loadContextFor(subjectName, seriesName, frameName, {
        preserveSelection: true,
      });
      if (reloaded) {
        showToast(
          `${draft.vertebra} 模板已保存（v${savedTemplate.version}）`,
          'success',
        );
      } else {
        showToast('模板已保存，但重新载入上下文失败', 'error');
      }
    } catch (error) {
      showToast(`保存模板失败：${errorMessage(error)}`, 'error');
    } finally {
      endBusy();
    }
  }, [
    applyTemplateDraft,
    beginBusy,
    endBusy,
    loadContextFor,
    setActiveVertebra,
    setSelection,
    showToast,
  ]);

  const deleteTemplateVariant = useCallback(
    async (explicitVertebra?: Vertebra, sourceImage?: string): Promise<string | null> => {
      if (candidateRef.current || templateDraftRef.current) {
        return '请先完成或取消当前操作，再删除模板。';
      }
      if (!beginBusy('template-delete')) return '正在处理其他操作，请稍候。';
      const subjectName = subjectRef.current;
      const level = explicitVertebra ?? vertebraRef.current;
      const ctxData = contextRef.current;
      const variants = ctxData?.templates?.[level] ?? [];
      const template = resolveTemplateVariant(variants, templateChoicesRef.current[level]);
      const source = sourceImage ?? template?.source_image;
      if (!subjectName || !source) {
        endBusy();
        return '没有可删除的活动模板。';
      }
      try {
        await deleteTemplateApi({
          subject: subjectName,
          vertebra: level,
          source_image: source,
        });
        const nextChoices = { ...templateChoicesRef.current };
        delete nextChoices[level];
        templateChoicesRef.current = nextChoices;
        setTemplateChoices(nextChoices);
        const seriesName = seriesRef.current;
        const frameName = frameRef.current;
        if (seriesName && frameName) {
          await loadContextFor(subjectName, seriesName, frameName, {
            preserveSelection: true,
          });
        }
        showToast(`${level} 模板变体已删除`, 'success');
        return null;
      } catch (error) {
        const message = errorMessage(error);
        showToast(`删除模板失败：${message}`, 'error');
        return message;
      } finally {
        endBusy();
      }
    },
    [beginBusy, endBusy, loadContextFor, showToast],
  );

  const updateCandidateTransform = useCallback(
    (transform: Transform) => {
      const current = candidateRef.current;
      if (!current) return;
      const next: Candidate = {
        ...current,
        transform: { ...transform },
      };
      candidateRef.current = next;
      setCandidate(next);
    },
    [],
  );

  const updateCandidateStage = useCallback((stage: 'place' | 'transform') => {
    const current = candidateRef.current;
    if (!current) return;
    const next: Candidate = { ...current, stage };
    candidateRef.current = next;
    setCandidate(next);
  }, []);

  useEffect(() => {
    setGuidance(null);
    if (
      !candidate ||
      candidate.stage !== 'transform' ||
      templateDraft ||
      busy ||
      !subject ||
      !series ||
      !frame
    ) {
      return;
    }
    const key = candidateGuidanceKey(candidate);
    let cancelled = false;
    const timer = window.setTimeout(() => {
      void fetchGuidanceSuggestion({
        subject,
        series,
        frame,
        vertebra: candidate.vertebra,
        transform: { ...candidate.transform },
        template_version: candidate.template.version,
        template_source: candidate.template.source_image,
      })
        .then((response) => {
          if (cancelled) return;
          const suggestion = response.suggestion;
          if (
            !suggestion ||
            (suggestion.dx === 0 && suggestion.dy === 0) ||
            suggestion.gain < 0.01
          ) {
            setGuidance(null);
            return;
          }
          setGuidance({ ...suggestion, key });
        })
        .catch(() => {
          if (!cancelled) setGuidance(null);
        });
    }, 450);
    return () => {
      cancelled = true;
      window.clearTimeout(timer);
    };
  }, [
    subject,
    series,
    frame,
    candidate?.vertebra,
    candidate?.stage,
    candidate?.template.version,
    candidate?.template.source_image,
    candidate?.transform.cx,
    candidate?.transform.cy,
    candidate?.transform.lam,
    candidate?.transform.phi_deg,
    templateDraft,
    busy,
  ]);

  const applyGuidance = useCallback(() => {
    const suggestion = guidanceRef.current;
    const current = candidateRef.current;
    if (!suggestion || !current) return;
    if (candidateGuidanceKey(current) !== suggestion.key) {
      setGuidance(null);
      return;
    }
    setGuidance(null);
    updateCandidateTransform({
      ...current.transform,
      cx: current.transform.cx + suggestion.dx,
      cy: current.transform.cy + suggestion.dy,
    });
    showToast(
      `已应用贴合建议 (${suggestion.dx}, ${suggestion.dy})`,
      'info',
    );
  }, [showToast, updateCandidateTransform]);

  const dismissGuidance = useCallback(() => setGuidance(null), []);

  const flipAction = useCallback(() => {
    const draft = templateDraftRef.current;
    if (draft) {
      mutateDraft((current) => {
        current.sign = -current.sign;
        return current;
      });
      return;
    }
    const cand = candidateRef.current;
    if (cand) {
      const next: Candidate = { ...cand, sign: -cand.sign };
      candidateRef.current = next;
      setCandidate(next);
      return;
    }
    if (busyRef.current) return;
    const level = selectedRef.current;
    const ctxData = contextRef.current;
    const subjectName = subjectRef.current;
    const seriesName = seriesRef.current;
    const frameName = frameRef.current;
    if (!level || !ctxData || !subjectName || !seriesName || !frameName) return;
    const measurement = ctxData.frame_detail?.vertebrae?.[level];
    if (!measurement) {
      showToast('请先选择已标注椎体', 'info');
      return;
    }
    if (
      measurement.direction_status != null &&
      measurement.direction_status !== 'measured'
    ) {
      showToast('该椎体方向缺失，无法反转；请先清除方向缺失', 'error');
      return;
    }
    if (!measurement.transform) {
      showToast('缺少模板变换信息，无法反转方向', 'error');
      return;
    }
    if (!beginBusy('flip')) return;
    void (async () => {
      try {
        await saveMeasurement({
          subject: subjectName,
          series: seriesName,
          frame: frameName,
          vertebra: level,
          transform: { ...measurement.transform! },
          sign: -measurement.sign,
          template_version: measurement.template_version ?? 1,
          template_source: measurement.template_source ?? '',
          review_state: measurement.review_state ?? 'confirmed',
          source: 'web',
          repeat: activeRepeatRef.current ?? undefined,
        });
        const reloaded = await loadContextFor(subjectName, seriesName, frameName, {
          preserveSelection: true,
        });
        if (reloaded) showToast(`${level} 方向已反转`, 'success');
        else showToast('方向已保存，但重新载入上下文失败', 'error');
      } catch (error) {
        showToast(`反转失败：${errorMessage(error)}`, 'error');
      } finally {
        endBusy();
      }
    })();
  }, [beginBusy, endBusy, loadContextFor, mutateDraft, showToast]);

  const saveDraft = useCallback(
    async (advance = false): Promise<void> => {
      const cand = candidateRef.current;
      const subjectName = subjectRef.current;
      const seriesName = seriesRef.current;
      const frameName = frameRef.current;
      if (!cand || !subjectName || !seriesName || !frameName) return;
      if (!beginBusy('save')) return;
      try {
        await saveMeasurement({
          subject: subjectName,
          series: seriesName,
          frame: frameName,
          vertebra: cand.vertebra,
          transform: { ...cand.transform },
          sign: cand.sign,
          template_version: cand.template.version,
          template_source: cand.template.source_image,
          review_state: 'draft',
          source: 'web',
          repeat: activeRepeatRef.current ?? undefined,
        });
        rememberTransform(subjectName, seriesName, cand.vertebra, cand.transform);
        applyCandidate(null);
        setActiveVertebra(cand.vertebra);
        setSelection(cand.vertebra);
        const reloaded = await loadContextFor(subjectName, seriesName, frameName, {
          preserveSelection: true,
        });
        if (reloaded) {
          showToast(`${cand.vertebra} 草稿已保存`, 'success');
          if (advance) await stepFrameInternal(1);
        } else {
          showToast('草稿已保存，但重新载入上下文失败', 'error');
        }
      } catch (error) {
        showToast(`保存草稿失败：${errorMessage(error)}`, 'error');
      } finally {
        endBusy();
      }
    },
    [
      applyCandidate,
      beginBusy,
      endBusy,
      loadContextFor,
      rememberTransform,
      setActiveVertebra,
      setSelection,
      showToast,
      stepFrameInternal,
    ],
  );

  const confirmCurrent = useCallback(
    async (advance = false): Promise<void> => {
      if (busyRef.current) return;
      const subjectName = subjectRef.current;
      const seriesName = seriesRef.current;
      const frameName = frameRef.current;
      if (!subjectName || !seriesName || !frameName) return;
      const cand = candidateRef.current;

      if (cand) {
        if (!beginBusy('confirm')) return;
        const existing = contextRef.current?.frame_detail?.vertebrae?.[cand.vertebra];
        const existingConfirmed = existing?.review_state === 'confirmed';
        let saved = false;
        try {
          if (existingConfirmed) {
            await saveMeasurement({
              subject: subjectName,
              series: seriesName,
              frame: frameName,
              vertebra: cand.vertebra,
              transform: { ...cand.transform },
              sign: cand.sign,
              template_version: cand.template.version,
              template_source: cand.template.source_image,
              review_state: 'confirmed',
              source: 'web',
              repeat: activeRepeatRef.current ?? undefined,
            });
            saved = true;
          } else {
            await saveMeasurement({
              subject: subjectName,
              series: seriesName,
              frame: frameName,
              vertebra: cand.vertebra,
              transform: { ...cand.transform },
              sign: cand.sign,
              template_version: cand.template.version,
              template_source: cand.template.source_image,
              review_state: 'draft',
              source: 'web',
              repeat: activeRepeatRef.current ?? undefined,
            });
            saved = true;
            await confirmMeasurements({
              subject: subjectName,
              series: seriesName,
              frame: frameName,
              vertebrae: [cand.vertebra],
              repeat: activeRepeatRef.current ?? undefined,
            });
          }
          rememberTransform(subjectName, seriesName, cand.vertebra, cand.transform);
          applyCandidate(null);
          setActiveVertebra(cand.vertebra);
          setSelection(cand.vertebra);
          const reloaded = await loadContextFor(subjectName, seriesName, frameName, {
            preserveSelection: true,
          });
          if (reloaded) {
            showToast(`${cand.vertebra} 已确认`, 'success');
            if (advance) await stepFrameInternal(1);
          } else {
            showToast('已确认，但重新载入上下文失败', 'error');
          }
        } catch (error) {
          if (saved) {
            // Draft was accepted, but confirmation failed: show the saved draft.
            applyCandidate(null);
            setActiveVertebra(cand.vertebra);
            setSelection(cand.vertebra);
            await loadContextFor(subjectName, seriesName, frameName, {
              preserveSelection: true,
            });
            showToast(`草稿已保存，但确认失败：${errorMessage(error)}`, 'error');
          } else {
            const detail =
              error instanceof ApiError && error.status === 409
                ? `${errorMessage(error)}（已确认标注不会被草稿覆盖；可继续调整后点“确认”）`
                : errorMessage(error);
            showToast(`确认失败：${detail}`, 'error');
          }
        } finally {
          endBusy();
        }
        return;
      }

      const level = selectedRef.current;
      if (!level) return;
      const ctxData = contextRef.current;
      const measurement = ctxData?.frame_detail?.vertebrae?.[level];
      const missing = ctxData?.frame_detail?.missing?.[level];
      if (measurement?.review_state !== 'draft' && missing?.review_state !== 'draft') {
        return;
      }
      if (!beginBusy('confirm')) return;
      try {
        await confirmMeasurements({
          subject: subjectName,
          series: seriesName,
          frame: frameName,
          vertebrae: [level],
          repeat: activeRepeatRef.current ?? undefined,
        });
        const reloaded = await loadContextFor(subjectName, seriesName, frameName, {
          preserveSelection: true,
        });
        if (reloaded) showToast(`${level} 已确认`, 'success');
        else showToast('已确认，但重新载入上下文失败', 'error');
      } catch (error) {
        showToast(`确认失败：${errorMessage(error)}`, 'error');
      } finally {
        endBusy();
      }
    },
    [
      applyCandidate,
      beginBusy,
      endBusy,
      loadContextFor,
      rememberTransform,
      setActiveVertebra,
      setSelection,
      showToast,
      stepFrameInternal,
    ],
  );

  const confirmFrame = useCallback(async (): Promise<void> => {
    if (candidateRef.current || busyRef.current) return;
    const subjectName = subjectRef.current;
    const seriesName = seriesRef.current;
    const frameName = frameRef.current;
    if (!subjectName || !seriesName || !frameName) return;
    if (!beginBusy('confirm-frame')) return;
    try {
      await confirmMeasurements({
        subject: subjectName,
        series: seriesName,
        frame: frameName,
        repeat: activeRepeatRef.current ?? undefined,
      });
      const reloaded = await loadContextFor(subjectName, seriesName, frameName, {
        preserveSelection: true,
      });
      if (reloaded) showToast('整帧草稿已确认', 'success');
      else showToast('已确认，但重新载入上下文失败', 'error');
    } catch (error) {
      showToast(`确认整帧失败：${errorMessage(error)}`, 'error');
    } finally {
      endBusy();
    }
  }, [beginBusy, endBusy, loadContextFor, showToast]);

  const deleteSelected = useCallback(async (): Promise<void> => {
    if (candidateRef.current) {
      showToast('请先确认或按 Esc 取消当前操作，再删除', 'info');
      return;
    }
    if (templateDraftRef.current) {
      showToast('请先保存或取消模板编辑，再删除', 'info');
      return;
    }
    if (!beginBusy('delete')) return;
    const subjectName = subjectRef.current;
    const seriesName = seriesRef.current;
    const frameName = frameRef.current;
    const level = selectedRef.current;
    if (!subjectName || !seriesName || !frameName || !level) {
      endBusy();
      return;
    }
    try {
      const frameDetail = contextRef.current?.frame_detail;
      const existing = frameDetail?.vertebrae?.[level] ?? frameDetail?.missing?.[level];
      await deleteMeasurement({
        subject: subjectName,
        series: seriesName,
        frame: frameName,
        vertebra: level,
        repeat: activeRepeatRef.current ?? undefined,
        overwrite_confirmed: existing?.review_state === 'confirmed' ? true : undefined,
      });
      setSelection(null);
      const reloaded = await loadContextFor(subjectName, seriesName, frameName, {
        preserveSelection: true,
      });
      if (reloaded) showToast(`${level} 标注已删除`, 'success');
      else showToast('已删除，但重新载入上下文失败', 'error');
    } catch (error) {
      showToast(`删除失败：${errorMessage(error)}`, 'error');
    } finally {
      endBusy();
    }
  }, [beginBusy, endBusy, loadContextFor, setSelection, showToast]);

  const submitMissing = useCallback(
    async (payload: {
      reason: string;
      note: string;
      position: string;
      direction: string;
    }): Promise<string | null> => {
      if (templateDraftRef.current) return '请先保存或取消模板编辑，再修改可见性。';
      if (!beginBusy('missing')) return '正在处理其他操作，请稍候。';
      const subjectName = subjectRef.current;
      const seriesName = seriesRef.current;
      const frameName = frameRef.current;
      const level = vertebraRef.current;
      if (!subjectName || !seriesName || !frameName) {
        endBusy();
        return '没有可用的当前帧。';
      }
      try {
        await markMissing({
          subject: subjectName,
          series: seriesName,
          frame: frameName,
          vertebra: level,
          reason: payload.reason,
          note: payload.note,
          position: payload.position,
          direction: payload.direction,
          position_status: payload.position,
          direction_status: payload.direction,
          review_state: 'confirmed',
          repeat: activeRepeatRef.current ?? undefined,
        });
        setSelection(level);
        const reloaded = await loadContextFor(subjectName, seriesName, frameName, {
          preserveSelection: true,
        });
        if (!reloaded) {
          const message = '可见性已保存，但重新载入上下文失败。';
          showToast(message, 'error');
          return message;
        }
        const fullMissing = payload.position !== 'measured';
        const directionMissing = payload.direction !== 'measured';
        showToast(
          fullMissing
            ? `${level} 已标记缺失`
            : directionMissing
              ? `${level} 方向已设为缺失`
              : `${level} 可见性已更新`,
          'success',
        );
        return null;
      } catch (error) {
        const message = errorMessage(error);
        showToast(`更新可见性失败：${message}`, 'error');
        return message;
      } finally {
        endBusy();
      }
    },
    [beginBusy, endBusy, loadContextFor, setSelection, showToast],
  );

  const clearMissing = useCallback(
    async (level: Vertebra): Promise<string | null> => {
      if (!beginBusy('missing')) return '正在处理其他操作，请稍候。';
      const subjectName = subjectRef.current;
      const seriesName = seriesRef.current;
      const frameName = frameRef.current;
      if (!subjectName || !seriesName || !frameName) {
        endBusy();
        return '没有可用的当前帧。';
      }
      try {
        await clearMissingApi({
          subject: subjectName,
          series: seriesName,
          frame: frameName,
          vertebra: level,
          repeat: activeRepeatRef.current ?? undefined,
        });
        setSelection(level);
        const reloaded = await loadContextFor(subjectName, seriesName, frameName, {
          preserveSelection: true,
        });
        if (!reloaded) {
          const message = '可见性已清除，但重新载入上下文失败。';
          showToast(message, 'error');
          return message;
        }
        showToast(`${level} 缺失标记已清除`, 'success');
        return null;
      } catch (error) {
        const message = errorMessage(error);
        showToast(`清除缺失失败：${message}`, 'error');
        return message;
      } finally {
        endBusy();
      }
    },
    [beginBusy, endBusy, loadContextFor, setSelection, showToast],
  );

  const reloadFrame = useCallback(async (silent = false): Promise<void> => {
    if (busyRef.current) return;
    if (templateDraftRef.current) {
      showToast('请先保存或取消模板编辑，再重新载入', 'info');
      return;
    }
    const hadCandidate = Boolean(candidateRef.current);
    if (hadCandidate) applyCandidate(null);
    const repeat = activeRepeatRef.current;
    const subjectName = subjectRef.current;
    const seriesName = seriesRef.current;
    const currentFrame = frameRef.current;
    if (!subjectName || !seriesName || !currentFrame) {
      await initialize();
      return;
    }
    const token = contextTokenRef.current + 1;
    contextTokenRef.current = token;
    setContextLoading(true);
    setContextError(null);
    try {
      const [framesResponse, rawContext] = await Promise.all([
        fetchFrames({
          subject: subjectName,
          series: seriesName,
          offset: 0,
          limit: 5000,
          repeat: repeat ?? undefined,
        }),
        fetchContext({
          subject: subjectName,
          series: seriesName,
          frame: currentFrame,
          repeat: repeat ?? undefined,
        }),
      ]);
      if (token !== contextTokenRef.current) return;
      const list = normalizeFrameList(framesResponse.frames);
      framesRef.current = list;
      setFrames(list);
      const normalized = normalizeContext(rawContext);
      contextRef.current = normalized;
      setContext(normalized);
      setFrames(
        updateFrameStatus(
          list,
          currentFrame,
          normalized.frame_status,
          frameDraftCounts(normalized.frame_detail),
        ),
      );
      const currentRepeatIds = normalizeRepeatIds(normalized.repeat_ids);
      if (repeat && !currentRepeatIds.includes(repeat)) currentRepeatIds.push(repeat);
      setRepeatIdsBoth(currentRepeatIds);
      applyBranches(normalized.branches ?? []);
      applyHistory(normalized.history);
      setContextLoading(false);
      setImageNonce((value) => value + 1);
      const currentSelected = selectedRef.current;
      if (currentSelected && !frameSignatureHas(normalized.frame_detail, currentSelected)) {
        setSelection(null);
      }
      if (!list.some((item) => item.name === currentFrame) && list.length > 0) {
        const first = list[0].name;
        frameRef.current = first;
        setFrame(first);
        contextRef.current = null;
        setContext(null);
        await loadContextFor(subjectName, seriesName, first, {
          preserveSelection: true,
          repeat,
        });
      }
      if (!silent) {
        showToast(
          hadCandidate ? '已取消未保存的调整并重新载入当前帧' : '已重新载入当前帧',
          'success',
        );
      }
    } catch (error) {
      if (token !== contextTokenRef.current) return;
      setContextLoading(false);
      const message = errorMessage(error);
      setContextError(message);
      showToast(`重新载入失败：${message}`, 'error');
    }
  }, [applyBranches, applyCandidate, applyHistory, initialize, loadContextFor, setSelection, setRepeatIdsBoth, showToast]);

  const refreshFrameListOnly = useCallback(
    async (
      subjectName: string,
      seriesName: string,
      repeat: string | null,
    ): Promise<FrameInfo[]> => {
      try {
        const response = await fetchFrames({
          subject: subjectName,
          series: seriesName,
          offset: 0,
          limit: 5000,
          repeat: repeat ?? undefined,
        });
        const list = normalizeFrameList(response.frames);
        framesRef.current = list;
        setFrames(list);
        return list;
      } catch {
        return framesRef.current;
      }
    },
    [],
  );

  const historyStep = useCallback(
    async (direction: 'undo' | 'redo'): Promise<void> => {
      if (busyRef.current) return;
      if (candidateRef.current || templateDraftRef.current) {
        showToast('请先完成或取消当前操作，再撤销/重做', 'error');
        return;
      }
      const subjectName = subjectRef.current;
      if (!subjectName) return;
      if (!beginBusy(direction)) return;
      try {
        const response =
          direction === 'undo'
            ? await undoHistory(subjectName)
            : await redoHistory(subjectName);
        applyHistory(response.history);
        templateChoicesRef.current = {};
        setTemplateChoices({});
        const seriesName = seriesRef.current;
        const frameName = frameRef.current;
        if (seriesName) {
          try {
            const framesResponse = await fetchFrames({
              subject: subjectName,
              series: seriesName,
              offset: 0,
              limit: 5000,
              repeat: activeRepeatRef.current ?? undefined,
            });
            const list = normalizeFrameList(framesResponse.frames);
            framesRef.current = list;
            setFrames(list);
          } catch {
            // Keep the existing frame list; context reload still reports the frame.
          }
        }
        if (seriesName && frameName) {
          await loadContextFor(subjectName, seriesName, frameName, {
            preserveSelection: true,
          });
        }
        showToast(
          `${direction === 'undo' ? '已撤销' : '已重做'}：${response.action}`,
          'success',
        );
      } catch (error) {
        const message = errorMessage(error);
        showToast(
          `${direction === 'undo' ? '撤销' : '重做'}失败：${message}`,
          'error',
        );
      } finally {
        endBusy();
      }
    },
    [
      applyHistory,
      beginBusy,
      endBusy,
      loadContextFor,
      showToast,
    ],
  );

  const undo = useCallback(() => historyStep('undo'), [historyStep]);
  const redo = useCallback(() => historyStep('redo'), [historyStep]);

  const deleteRepeatCopy = useCallback(
    async (repeatId: string): Promise<string | null> => {
      if (candidateRef.current || templateDraftRef.current) {
        return '请先完成或取消当前操作，再删除盲标副本。';
      }
      if (busyRef.current) return '正在处理其他操作，请稍候。';
      const subjectName = subjectRef.current;
      if (!subjectName) return '没有当前对象。';
      if (!beginBusy('repeat-delete')) return '正在处理其他操作，请稍候。';
      try {
        const response = await deleteRepeatApi({
          subject: subjectName,
          repeat: repeatId,
        });
        const wasActive = activeRepeatRef.current === repeatId;
        if (wasActive) {
          setRepeatState(null);
        }
        const seriesName = seriesRef.current;
        const frameName = frameRef.current;
        if (seriesName && frameName) {
          await loadContextFor(subjectName, seriesName, frameName, {
            repeat: wasActive ? null : activeRepeatRef.current,
            preserveSelection: true,
          });
        }
        if (seriesName) {
          await refreshFrameListOnly(
            subjectName,
            seriesName,
            wasActive ? null : activeRepeatRef.current,
          );
        }
        setRepeatIdsBoth(
          repeatIdsRef.current.filter((item) => item !== repeatId),
        );
        applyHistory(response.history);
        showToast(
          `已删除盲标副本 ${repeatId}（${response.deleted} 帧）`,
          'success',
        );
        return null;
      } catch (error) {
        const message = errorMessage(error);
        showToast(`删除盲标副本失败：${message}`, 'error');
        return message;
      } finally {
        endBusy();
      }
    },
    [
      applyHistory,
      beginBusy,
      endBusy,
      loadContextFor,
      refreshFrameListOnly,
      setRepeatIdsBoth,
      setRepeatState,
      showToast,
    ],
  );

  const refreshHistory = useCallback(async (): Promise<void> => {
    const subjectName = subjectRef.current;
    if (!subjectName) return;
    try {
      const response = await fetchHistory(subjectName);
      if (subjectRef.current === subjectName) applyHistory(response);
    } catch {
      // History refresh is best-effort; mutations still work without it.
    }
  }, [applyHistory]);

  // ------------------------------------------------------------------
  // Phase 2 actions: repeats, batch/carry, branches, QC, export
  // ------------------------------------------------------------------
  const refreshRepeatIds = useCallback(async (): Promise<string[]> => {
    const subjectName = subjectRef.current;
    const seriesName = seriesRef.current;
    const frameName = frameRef.current;
    if (!subjectName || !seriesName || !frameName) return repeatIdsRef.current;
    try {
      const response = await fetchRepeats({
        subject: subjectName,
        series: seriesName,
        frame: frameName,
      });
      const ids = normalizeRepeatIds(response.repeat_ids);
      setRepeatIdsBoth(ids);
      return ids;
    } catch {
      return repeatIdsRef.current;
    }
  }, [setRepeatIdsBoth]);

  const selectRepeat = useCallback(
    (next: string | null) => {
      if (candidateRef.current) {
        showToast('请先确认或按 Esc 取消当前操作，再切换盲标', 'error');
        return;
      }
      if (templateDraftRef.current) {
        showToast('请先保存或取消模板编辑，再切换盲标', 'error');
        return;
      }
      if (busyRef.current) return;
      const normalized = next && next.trim() ? next.trim() : null;
      if ((activeRepeatRef.current ?? null) === normalized) return;
      const subjectName = subjectRef.current;
      const seriesName = seriesRef.current;
      const frameName = frameRef.current;
      if (!subjectName || !seriesName || !frameName) return;
      setRepeatState(normalized);
      applyCandidate(null);
      applyTemplateDraft(null);
      contextRef.current = null;
      setContext(null);
      setContextError(null);
      setSelection(null);
      if (normalized) {
        setRepeatIdsBoth([...new Set([...repeatIdsRef.current, normalized])]);
      }
      void refreshFrameListOnly(subjectName, seriesName, normalized);
      void loadContextFor(subjectName, seriesName, frameName, {
        repeat: normalized,
        preserveSelection: false,
      }).then((loaded) => {
        if (loaded) {
          showToast(
            normalized ? `已切换到盲标 ${normalized}` : '已返回原始标注',
            'success',
          );
        }
      });
    },
    [
      applyCandidate,
      applyTemplateDraft,
      loadContextFor,
      refreshFrameListOnly,
      setRepeatIdsBoth,
      setRepeatState,
      setSelection,
      showToast,
    ],
  );

  const startRepeat = useCallback(
    async (rawId: string): Promise<string | null> => {
      if (candidateRef.current || templateDraftRef.current) {
        return '请先完成或取消当前操作，再开始盲标。';
      }
      if (busyRef.current) return '正在处理其他操作，请稍候。';
      const id = rawId.trim();
      if (!id) return '请输入盲标 ID（如 R2）。';
      if (!/^[A-Za-z0-9_-]{1,32}$/.test(id)) {
        return '盲标 ID 仅支持字母、数字、下划线和连字符。';
      }
      const subjectName = subjectRef.current;
      const seriesName = seriesRef.current;
      const frameName = frameRef.current;
      if (!subjectName || !seriesName || !frameName) return '没有可用的当前帧。';
      setRepeatState(id);
      applyCandidate(null);
      applyTemplateDraft(null);
      contextRef.current = null;
      setContext(null);
      setContextError(null);
      setSelection(null);
      setRepeatIdsBoth([...new Set([...repeatIdsRef.current, id])]);
      void refreshFrameListOnly(subjectName, seriesName, id);
      const loaded = await loadContextFor(subjectName, seriesName, frameName, {
        repeat: id,
        preserveSelection: false,
      });
      if (!loaded) return '进入盲标失败，请检查 API 是否支持盲标重复。';
      showToast(`已进入盲标 ${id}（与原始标注隔离）`, 'success');
      return null;
    },
    [
      applyCandidate,
      applyTemplateDraft,
      loadContextFor,
      refreshFrameListOnly,
      setRepeatIdsBoth,
      setRepeatState,
      setSelection,
      showToast,
    ],
  );

  const getRepeatCompare = useCallback(
    async (repeatId: string): Promise<RepeatCompareResponse> => {
      const subjectName = subjectRef.current;
      const seriesName = seriesRef.current;
      const frameName = frameRef.current;
      if (!subjectName || !seriesName || !frameName) {
        throw new Error('没有可用的当前帧。');
      }
      try {
        return await fetchRepeatCompare({
          subject: subjectName,
          series: seriesName,
          frame: frameName,
          repeat: repeatId,
        });
      } catch (error) {
        showToast(`盲标对比失败：${errorMessage(error)}`, 'error');
        throw error;
      }
    },
    [showToast],
  );

  const getRepeatAggregate = useCallback(async (): Promise<RepeatAggregateResponse> => {
    const subjectName = subjectRef.current;
    if (!subjectName) throw new Error('没有当前对象。');
    try {
      return await fetchRepeatAggregate(subjectName);
    } catch (error) {
      showToast(`盲标汇总失败：${errorMessage(error)}`, 'error');
      throw error;
    }
  }, [showToast]);

  const batchApply = useCallback(
    async (
      level: Vertebra,
      count: number,
      allTemplates = false,
    ): Promise<string | null> => {
      if (candidateRef.current || templateDraftRef.current) {
        return '请先完成或取消当前操作，再批量应用。';
      }
      const rounded = Math.trunc(count);
      if (!Number.isFinite(rounded) || rounded < 1 || rounded > 50) {
        return '后续帧数需在 1–50 之间。';
      }
      if (!beginBusy('batch')) return '正在处理其他操作，请稍候。';
      const subjectName = subjectRef.current;
      const seriesName = seriesRef.current;
      const frameName = frameRef.current;
      if (!subjectName || !seriesName || !frameName) {
        endBusy();
        return '没有可用的当前帧。';
      }
      try {
        const repeat = activeRepeatRef.current ?? undefined;
        const response = await batchApplyMeasurements({
          subject: subjectName,
          series: seriesName,
          frame: frameName,
          vertebra: level,
          count: rounded,
          repeat,
          all_templates: allTemplates,
        });
        const framesRes = await fetchFrames({
          subject: subjectName,
          series: seriesName,
          offset: 0,
          limit: 5000,
          repeat: repeat,
        });
        const list = normalizeFrameList(framesRes.frames);
        framesRef.current = list;
        setFrames(list);
        const reloaded = await loadContextFor(subjectName, seriesName, frameName, {
          preserveSelection: true,
        });
        if (reloaded) {
          setFrames((previous) =>
            updateFrameStatus(
              previous,
              frameName,
              reloaded.frame_status,
              frameDraftCounts(reloaded.frame_detail),
            ),
          );
        }
        const created = countOf(response.created) ?? 0;
        const skipped = countOf(response.skipped) ?? 0;
        const failed = countOf(response.failed) ?? 0;
        const parts = [`生成 ${created} 帧草稿`];
        if (skipped) parts.push(`跳过 ${skipped}`);
        if (failed) parts.push(`失败 ${failed}`);
        showToast(
          `批量应用${
            allTemplates ? '全部模板' : ` ${level}`
          }${repeatScopeSuffix(repeat)}：${parts.join('，')}`,
          created > 0 ? 'success' : 'info',
        );
        return null;
      } catch (error) {
        const message = errorMessage(error);
        showToast(`批量应用失败${repeatScopeSuffix(activeRepeatRef.current)}：${message}`, 'error');
        return message;
      } finally {
        endBusy();
      }
    },
    [beginBusy, endBusy, loadContextFor, showToast],
  );

  const carryPrevious = useCallback(async (): Promise<string | null> => {
    if (candidateRef.current || templateDraftRef.current) {
      return '请先完成或取消当前操作，再沿用上一帧。';
    }
    if (!beginBusy('carry')) return '正在处理其他操作，请稍候。';
    const subjectName = subjectRef.current;
    const seriesName = seriesRef.current;
    const frameName = frameRef.current;
    if (!subjectName || !seriesName || !frameName) {
      endBusy();
      return '没有可用的当前帧。';
    }
    try {
      const repeat = activeRepeatRef.current ?? undefined;
      const response = await carryPreviousFrame({
        subject: subjectName,
        series: seriesName,
        frame: frameName,
        repeat,
      });
      const reloaded = await loadContextFor(subjectName, seriesName, frameName, {
        preserveSelection: true,
      });
      const created =
        countOf(response.created) ??
        countOf((response as Record<string, unknown>).copied) ??
        countOf((response as Record<string, unknown>).vertebrae);
      if (reloaded) {
        showToast(
          created !== null
            ? created > 0
              ? `已沿用上一帧 ${created} 个椎体草稿${repeatScopeSuffix(repeat)}`
              : `上一帧没有可沿用的标注${repeatScopeSuffix(repeat)}`
            : `已沿用上一帧标注${repeatScopeSuffix(repeat)}`,
          created === 0 ? 'info' : 'success',
        );
      } else {
        showToast('已沿用上一帧，但重新载入上下文失败', 'error');
      }
      return null;
    } catch (error) {
      const message = errorMessage(error);
      showToast(`沿用上一帧失败${repeatScopeSuffix(activeRepeatRef.current)}：${message}`, 'error');
      return message;
    } finally {
      endBusy();
    }
  }, [beginBusy, endBusy, loadContextFor, showToast]);

  const refreshBranches = useCallback(async (): Promise<BranchRecord[]> => {
    const subjectName = subjectRef.current;
    const seriesName = seriesRef.current;
    if (!subjectName || !seriesName) return branchesRef.current;
    try {
      const response = await fetchBranches({ subject: subjectName, series: seriesName });
      applyBranches(response.branches);
      return normalizeBranches(response.branches);
    } catch {
      return branchesRef.current;
    }
  }, [applyBranches]);

  const saveBranch = useCallback(
    async (input: {
      action: string;
      phase: string;
      start: string;
      end: string;
      index?: number;
    }): Promise<string | null> => {
      if (candidateRef.current || templateDraftRef.current) {
        return '请先完成或取消当前操作，再编辑分支。';
      }
      if (!input.start || !input.end) return '请选择起止帧。';
      if (!beginBusy('branch')) return '正在处理其他操作，请稍候。';
      const subjectName = subjectRef.current;
      const seriesName = seriesRef.current;
      if (!subjectName || !seriesName) {
        endBusy();
        return '没有可用的当前序列。';
      }
      try {
        const response = await saveBranchApi({
          subject: subjectName,
          series: seriesName,
          action: input.action,
          phase: input.phase,
          start: input.start,
          end: input.end,
          index: input.index,
        });
        applyBranches(response.branches);
        await refreshHistory();
        showToast(input.index !== undefined ? '动作分支已更新' : '动作分支已新建', 'success');
        return null;
      } catch (error) {
        const message = errorMessage(error);
        showToast(`保存分支失败：${message}`, 'error');
        return message;
      } finally {
        endBusy();
      }
    },
    [applyBranches, beginBusy, endBusy, refreshHistory, showToast],
  );

  const deleteBranch = useCallback(
    async (index: number): Promise<string | null> => {
      if (candidateRef.current || templateDraftRef.current) {
        return '请先完成或取消当前操作，再删除分支。';
      }
      if (!beginBusy('branch')) return '正在处理其他操作，请稍候。';
      const subjectName = subjectRef.current;
      const seriesName = seriesRef.current;
      if (!subjectName || !seriesName) {
        endBusy();
        return '没有可用的当前序列。';
      }
      try {
        const response = await deleteBranchApi({
          subject: subjectName,
          series: seriesName,
          index,
        });
        applyBranches(response.branches);
        await refreshHistory();
        showToast('动作分支已删除', 'success');
        return null;
      } catch (error) {
        const message = errorMessage(error);
        showToast(`删除分支失败：${message}`, 'error');
        return message;
      } finally {
        endBusy();
      }
    },
    [applyBranches, beginBusy, endBusy, refreshHistory, showToast],
  );

  const runQc = useCallback(
    async (limit = 1000): Promise<QCIssue[]> => {
      const subjectName = subjectRef.current;
      if (!subjectName) throw new Error('没有当前对象。');
      try {
        const response = await fetchQc({ subject: subjectName, limit });
        return Array.isArray(response.issues) ? response.issues : [];
      } catch (error) {
        showToast(`载入可疑帧失败：${errorMessage(error)}`, 'error');
        throw error;
      }
    },
    [showToast],
  );

  const jumpToQcIssue = useCallback(
    async (issue: QCIssue): Promise<void> => {
      if (candidateRef.current || templateDraftRef.current) {
        showToast('请先完成或取消当前操作，再跳转到 QC 帧', 'error');
        return;
      }
      if (!beginBusy('qc-jump')) return;
      try {
        const loaded = await openSeriesFrame(issue.series, issue.frame);
        if (!loaded) {
          showToast(`无法跳转到 ${issue.series}/${issue.frame}`, 'error');
          return;
        }
        const level = VERTEBRAE.includes(issue.vertebra as Vertebra)
          ? (issue.vertebra as Vertebra)
          : null;
        if (level) {
          setActiveVertebra(level);
          if (frameSignatureHas(contextRef.current?.frame_detail, level)) {
            setSelection(level);
          }
        }
        showToast(`已跳转到 ${issue.frame}`, 'info');
      } finally {
        endBusy();
      }
    },
    [beginBusy, endBusy, openSeriesFrame, setActiveVertebra, setSelection, showToast],
  );

  const jumpToAgentResult = useCallback(
    async (target: {
      series: string;
      frame: string;
      vertebra?: Vertebra | null;
      repeat?: string | null;
    }): Promise<void> => {
      if (candidateRef.current || templateDraftRef.current) {
        showToast('请先完成或取消当前操作，再跳转', 'error');
        return;
      }
      if (!beginBusy('agent-jump')) return;
      try {
        const subjectName = subjectRef.current;
        if (!subjectName) return;
        const targetSeries = target.series || seriesRef.current;
        if (!targetSeries) return;
        const targetRepeat = target.repeat ?? null;
        if (targetRepeat !== (activeRepeatRef.current ?? null)) {
          setRepeatState(targetRepeat);
          if (targetRepeat) {
            setRepeatIdsBoth([...new Set([...repeatIdsRef.current, targetRepeat])]);
          }
        }
        if (targetSeries !== seriesRef.current) {
          seriesRef.current = targetSeries;
          setSeries(targetSeries);
          framesRef.current = [];
          setFrames([]);
          setFramesLoading(true);
        }
        applyCandidate(null);
        applyTemplateDraft(null);
        const framesResponse = await fetchFrames({
          subject: subjectName,
          series: targetSeries,
          offset: 0,
          limit: 5000,
          repeat: targetRepeat ?? undefined,
        });
        const list = normalizeFrameList(framesResponse.frames);
        framesRef.current = list;
        setFrames(list);
        setFramesLoading(false);
        setFramesError(null);
        const match = list.find(
          (item) => item.name === target.frame || item.stem === target.frame,
        );
        const frameName = match?.name ?? target.frame;
        frameRef.current = frameName;
        setFrame(frameName);
        contextRef.current = null;
        setContext(null);
        setContextError(null);
        const loaded = await loadContextFor(subjectName, targetSeries, frameName, {
          repeat: targetRepeat,
          preserveSelection: false,
        });
        if (!loaded) {
          showToast('无法跳转到该结果', 'error');
          return;
        }
        const level =
          target.vertebra && VERTEBRAE.includes(target.vertebra as Vertebra)
            ? (target.vertebra as Vertebra)
            : null;
        if (level) {
          setActiveVertebra(level);
          if (frameSignatureHas(loaded.frame_detail, level)) {
            setSelection(level);
          }
        }
      } catch (error) {
        showToast(`跳转失败：${errorMessage(error)}`, 'error');
      } finally {
        endBusy();
      }
    },
    [
      applyCandidate,
      applyTemplateDraft,
      beginBusy,
      endBusy,
      loadContextFor,
      setActiveVertebra,
      setRepeatIdsBoth,
      setRepeatState,
      setSelection,
      showToast,
    ],
  );

  const exportData = useCallback(
    async (format: ExportFormat, confirmedOnly = false): Promise<string | null> => {
      const subjectName = subjectRef.current;
      if (!subjectName) return '没有当前对象。';
      if (!beginBusy('export')) return '正在处理其他操作，请稍候。';
      try {
        const { blob, filename } = await downloadExport(
          subjectName,
          format,
          confirmedOnly,
        );
        const url = URL.createObjectURL(blob);
        const anchor = document.createElement('a');
        anchor.href = url;
        anchor.download = filename;
        anchor.style.display = 'none';
        document.body.appendChild(anchor);
        anchor.click();
        anchor.remove();
        window.setTimeout(() => URL.revokeObjectURL(url), 1000);
        showToast(`已导出 ${filename}`, 'success');
        return null;
      } catch (error) {
        const message = errorMessage(error);
        showToast(`导出失败：${message}`, 'error');
        return message;
      } finally {
        endBusy();
      }
    },
    [beginBusy, endBusy, showToast],
  );

  const runExportSummary = useCallback(async (): Promise<ExportSummary> => {
    const subjectName = subjectRef.current;
    if (!subjectName) throw new Error('没有当前对象。');
    try {
      return await fetchExportSummary(subjectName);
    } catch (error) {
      showToast(`导出前统计失败：${errorMessage(error)}`, 'error');
      throw error;
    }
  }, [showToast]);

  const toggleInvert = useCallback(() => setInvert((value) => !value), []);
  const toggleOverlay = useCallback(() => setOverlay((value) => !value), []);
  const toggleCrosshair = useCallback(() => setCrosshair((value) => !value), []);
  const toggleOnionSkin = useCallback(() => setOnionSkin((value) => !value), []);

  const activeVariants = useMemo<TemplateVariant[]>(() => {
    if (!context || !vertebra) return [];
    return context.templates?.[vertebra] ?? [];
  }, [context, vertebra]);

  const activeTemplate = useMemo(
    () => resolveTemplateVariant(activeVariants, templateChoices[vertebra]),
    [activeVariants, templateChoices, vertebra],
  );

  const selectedMeasurement = useMemo<Measurement | null>(() => {
    if (!selected || !context) return null;
    return context.frame_detail?.vertebrae?.[selected] ?? null;
  }, [context, selected]);

  const selectedMissing = useMemo<MissingRecord | null>(() => {
    if (!selected || !context) return null;
    return context.frame_detail?.missing?.[selected] ?? null;
  }, [context, selected]);

  const stats = useMemo(() => frameStats(context), [context]);

  const templateSet = useMemo(() => {
    const result = new Set<string>();
    if (!context?.templates) return result;
    for (const [level, list] of Object.entries(context.templates)) {
      if (list.length > 0) result.add(level);
    }
    return result;
  }, [context]);

  const recordedSet = useMemo(() => {
    const result = new Set<string>();
    const detail = context?.frame_detail;
    if (detail) {
      for (const level of Object.keys(detail.vertebrae ?? {})) result.add(level);
      for (const level of Object.keys(detail.missing ?? {})) result.add(level);
    }
    return result;
  }, [context]);

  const selectedMismatch = useMemo(
    () => isTemplateMismatch(selectedMeasurement, activeTemplate),
    [selectedMeasurement, activeTemplate],
  );

  const templateDraftGeometry = useMemo(
    () => (templateDraft ? buildTemplateDraftGeometry(templateDraft) : null),
    [templateDraft],
  );

  return {
    // data
    subjects,
    subject,
    seriesList,
    series,
    frames,
    frame,
    context,
    contextLoading,
    contextError,
    framesLoading,
    framesError,
    loadingSubjects,
    phase,
    bootError,
    bootErrorStatus,
    // view / annotation state
    vertebra,
    selected,
    selectedMeasurement,
    selectedMissing,
    selectedMismatch,
    candidate,
    activeVariants,
    activeTemplate,
    templateChoices,
    stats,
    templateSet,
    recordedSet,
    invert,
    overlay,
    crosshair,
    labelMode,
    imageMode,
    onionSkin,
    guidance,
    history,
    toast,
    busy,
    imageNonce,
    templateDraft,
    templateDraftGeometry,
    activeRepeat,
    repeatIds,
    branches,
    // navigation
    initialize,
    selectSubject,
    selectSeries,
    selectFrame,
    navigateFrame,
    retryFrames,
    retryContext,
    reloadFrame,
    selectVertebra,
    selectMeasurement,
    clearSelection,
    openSeriesFrame,
    // template / candidate
    selectTemplateVariant,
    enterPlacement,
    editSelected,
    cancelCandidate,
    updateCandidateTransform,
    updateCandidateStage,
    flipAction,
    startNewTemplate,
    editActiveTemplate,
    deleteTemplateVariant,
    addDraftPoint,
    popDraftPoint,
    closeDraftContour,
    dragDraftVertex,
    insertDraftVertex,
    deleteDraftVertex,
    pickDraftArcVertex,
    toggleDraftArcLong,
    rewindDraftToEndplate,
    cancelTemplateDraft,
    saveTemplateDraft,
    // persistence
    saveDraft,
    confirmCurrent,
    confirmFrame,
    deleteSelected,
    submitMissing,
    clearMissing,
    // phase 2 workflows
    refreshRepeatIds,
    selectRepeat,
    startRepeat,
    getRepeatCompare,
    getRepeatAggregate,
    batchApply,
    carryPrevious,
    deleteRepeat: deleteRepeatCopy,
    undo,
    redo,
    refreshBranches,
    saveBranch,
    deleteBranch,
    runQc,
    jumpToQcIssue,
    jumpToAgentResult,
    exportData,
    runExportSummary,
    // display toggles / toast
    toggleInvert,
    toggleOverlay,
    toggleCrosshair,
    toggleOnionSkin,
    setLabelMode,
    setImageMode,
    applyGuidance,
    dismissGuidance,
    showToast,
    dismissToast,
  };
}

export type AppState = ReturnType<typeof useAppState>;
