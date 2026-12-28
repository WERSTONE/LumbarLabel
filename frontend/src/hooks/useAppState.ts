import { useCallback, useEffect, useMemo, useRef, useState } from 'react';
import {
  ApiError,
  confirmMeasurements,
  deleteMeasurement,
  errorMessage,
  fetchContext,
  fetchFrames,
  fetchSeries,
  fetchSubjects,
  markMissing,
  saveMeasurement,
  trySelectTemplate,
} from '../api/client';
import {
  type ContextResponse,
  type FrameInfo,
  type FrameStatus,
  type Measurement,
  type MissingRecord,
  type SeriesInfo,
  type SubjectSummary,
  type TemplateVariant,
  type Transform,
  type Vertebra,
} from '../api/types';
import {
  isTemplateMismatch,
  frameStats,
  normalizeContext,
  normalizeSourcePath,
  resolveTemplateVariant,
  updateFrameStatus,
  variantLabel,
  type Candidate,
  type LabelMode,
  type TemplateChoice,
} from '../state';

export type { Candidate, LabelMode, TemplateChoice };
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
  const [loadingSubjects, setLoadingSubjects] = useState(false);
  const [framesLoading, setFramesLoading] = useState(false);
  const [framesError, setFramesError] = useState<string | null>(null);
  const [contextLoading, setContextLoading] = useState(false);
  const [contextError, setContextError] = useState<string | null>(null);
  const [vertebra, setVertebra] = useState<Vertebra>('L3');
  const [selected, setSelected] = useState<Vertebra | null>(null);
  const [candidate, setCandidate] = useState<Candidate | null>(null);
  const [invert, setInvert] = useState(false);
  const [overlay, setOverlay] = useState(true);
  const [crosshair, setCrosshair] = useState(false);
  const [labelMode, setLabelMode] = useState<LabelMode>('compact');
  const [templateChoices, setTemplateChoices] = useState<
    Partial<Record<Vertebra, TemplateChoice>>
  >({});
  const [toast, setToast] = useState<ToastState | null>(null);
  const [busy, setBusy] = useState<string | null>(null);
  const [imageNonce, setImageNonce] = useState(0);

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
      options?: { preserveSelection?: boolean },
    ): Promise<ContextResponse | null> => {
      const token = contextTokenRef.current + 1;
      contextTokenRef.current = token;
      setContextLoading(true);
      setContextError(null);
      try {
        const raw = await fetchContext({
          subject: subjectName,
          series: seriesName,
          frame: frameName,
        });
        if (token !== contextTokenRef.current) return null;
        const normalized = normalizeContext(raw);
        contextRef.current = normalized;
        setContext(normalized);
        setContextLoading(false);
        setFrames((previous) =>
          updateFrameStatus(previous, frameName, normalized.frame_status),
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
    [],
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
      try {
        const response = await fetchFrames({
          subject: subjectName,
          series: seriesName,
          offset: 0,
          limit: 5000,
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
    [applyCandidate, clearOpenFrame, loadContextFor],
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
    [applyCandidate, clearOpenFrame, loadFramesFor],
  );

  const initialize = useCallback(async (): Promise<void> => {
    const token = rootTokenRef.current + 1;
    rootTokenRef.current = token;
    setPhase('booting');
    setBootError(null);
    setLoadingSubjects(true);
    setFramesError(null);
    setContextError(null);
    try {
      // The Tauri shell shows the window immediately while the Python
      // sidecar is still starting. Retry transient connection failures for a
      // few seconds before surfacing the boot-error screen.
      const retryDelays = [350, 500, 700, 900, 1200, 1500, 2000];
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

  const selectSubject = useCallback(
    (name: string) => {
      if (name === subjectRef.current) return;
      if (candidateRef.current) {
        showToast('请先确认或按 Esc 取消当前操作，再切换对象', 'error');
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

  const flipAction = useCallback(() => {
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
  }, [beginBusy, endBusy, loadContextFor, showToast]);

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
            });
            saved = true;
            await confirmMeasurements({
              subject: subjectName,
              series: seriesName,
              frame: frameName,
              vertebrae: [cand.vertebra],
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
      await deleteMeasurement({
        subject: subjectName,
        series: seriesName,
        frame: frameName,
        vertebra: level,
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
    async (payload: { reason: string; note: string }): Promise<string | null> => {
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
          position: 'missing',
          direction: 'missing',
          review_state: 'confirmed',
        });
        setSelection(level);
        const reloaded = await loadContextFor(subjectName, seriesName, frameName, {
          preserveSelection: true,
        });
        if (!reloaded) {
          const message = '缺失已保存，但重新载入上下文失败。';
          showToast(message, 'error');
          return message;
        }
        showToast(`${level} 已标记缺失`, 'success');
        return null;
      } catch (error) {
        const message = errorMessage(error);
        showToast(`标记缺失失败：${message}`, 'error');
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
        await deleteMeasurement({
          subject: subjectName,
          series: seriesName,
          frame: frameName,
          vertebra: level,
        });
        if (selectedRef.current === level) setSelection(null);
        const reloaded = await loadContextFor(subjectName, seriesName, frameName, {
          preserveSelection: true,
        });
        if (!reloaded) {
          const message = '缺失已清除，但重新载入上下文失败。';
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

  const reloadFrame = useCallback(async (): Promise<void> => {
    if (busyRef.current) return;
    const hadCandidate = Boolean(candidateRef.current);
    if (hadCandidate) applyCandidate(null);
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
        fetchFrames({ subject: subjectName, series: seriesName, offset: 0, limit: 5000 }),
        fetchContext({ subject: subjectName, series: seriesName, frame: currentFrame }),
      ]);
      if (token !== contextTokenRef.current) return;
      const list = normalizeFrameList(framesResponse.frames);
      framesRef.current = list;
      setFrames(list);
      const normalized = normalizeContext(rawContext);
      contextRef.current = normalized;
      setContext(normalized);
      setFrames(updateFrameStatus(list, currentFrame, normalized.frame_status));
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
        await loadContextFor(subjectName, seriesName, first, { preserveSelection: true });
      }
      showToast(
        hadCandidate ? '已取消未保存的调整并重新载入当前帧' : '已重新载入当前帧',
        'success',
      );
    } catch (error) {
      if (token !== contextTokenRef.current) return;
      setContextLoading(false);
      const message = errorMessage(error);
      setContextError(message);
      showToast(`重新载入失败：${message}`, 'error');
    }
  }, [applyCandidate, initialize, loadContextFor, setSelection, showToast]);

  const toggleInvert = useCallback(() => setInvert((value) => !value), []);
  const toggleOverlay = useCallback(() => setOverlay((value) => !value), []);
  const toggleCrosshair = useCallback(() => setCrosshair((value) => !value), []);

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
    toast,
    busy,
    imageNonce,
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
    // template / candidate
    selectTemplateVariant,
    enterPlacement,
    editSelected,
    cancelCandidate,
    updateCandidateTransform,
    updateCandidateStage,
    flipAction,
    // persistence
    saveDraft,
    confirmCurrent,
    confirmFrame,
    deleteSelected,
    submitMissing,
    clearMissing,
    // display toggles / toast
    toggleInvert,
    toggleOverlay,
    toggleCrosshair,
    setLabelMode,
    showToast,
    dismissToast,
  };
}

export type AppState = ReturnType<typeof useAppState>;
