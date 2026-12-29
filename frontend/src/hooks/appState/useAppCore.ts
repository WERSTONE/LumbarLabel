import { useCallback, useEffect, useRef, useState } from 'react';
import type {
  BranchRecord,
  ContextResponse,
  FrameInfo,
  GuidanceResponse,
  HistoryState,
  SeriesInfo,
  SubjectSummary,
  Transform,
  Vertebra,
} from '../../api/types';
import {
  normalizeBranches,
  normalizeHistory,
  type Candidate,
  type ImageMode,
  type LabelMode,
  type TemplateChoice,
  type TemplateDraft,
} from '../../state';
import {
  IMAGE_MODE_VALUES,
  LABEL_MODE_VALUES,
  readStoredChoice,
  readStoredFlag,
  transformKey,
  type AppPhase,
  type ToastState,
  type ToastTone,
} from './helpers';

export function useAppCore() {
  const [subjects, setSubjects] = useState<SubjectSummary[]>([]);
  const [dataRoot, setDataRoot] = useState<string | null>(null);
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

  const toggleInvert = useCallback(() => setInvert((value) => !value), []);
  const toggleOverlay = useCallback(() => setOverlay((value) => !value), []);
  const toggleCrosshair = useCallback(() => setCrosshair((value) => !value), []);
  const toggleOnionSkin = useCallback(() => setOnionSkin((value) => !value), []);

  return {
    subjects, setSubjects,
    dataRoot, setDataRoot,
    subject, setSubject,
    seriesList, setSeriesList,
    series, setSeries,
    frames, setFrames,
    frame, setFrame,
    context, setContext,
    phase, setPhase,
    bootError, setBootError,
    bootErrorStatus, setBootErrorStatus,
    loadingSubjects, setLoadingSubjects,
    framesLoading, setFramesLoading,
    framesError, setFramesError,
    contextLoading, setContextLoading,
    contextError, setContextError,
    vertebra, setVertebra,
    selected, setSelected,
    candidate, setCandidate,
    invert, setInvert,
    overlay, setOverlay,
    crosshair, setCrosshair,
    labelMode, setLabelMode,
    imageMode, setImageMode,
    onionSkin, setOnionSkin,
    guidance, setGuidance,
    history, setHistory,
    templateChoices, setTemplateChoices,
    toast, setToast,
    busy, setBusy,
    imageNonce, setImageNonce,
    templateDraft, setTemplateDraft,
    activeRepeat, setActiveRepeat,
    repeatIds, setRepeatIds,
    branches, setBranches,
    subjectRef,
    seriesRef,
    frameRef,
    framesRef,
    contextRef,
    selectedRef,
    vertebraRef,
    candidateRef,
    templateChoicesRef,
    busyRef,
    rootTokenRef,
    subjectTokenRef,
    framesTokenRef,
    contextTokenRef,
    toastIdRef,
    lastTransformsRef,
    templateDraftRef,
    activeRepeatRef,
    repeatIdsRef,
    branchesRef,
    guidanceRef,
    showToast,
    dismissToast,
    beginBusy,
    endBusy,
    rememberTransform,
    applyCandidate,
    applyTemplateDraft,
    setRepeatState,
    setRepeatIdsBoth,
    applyBranches,
    applyHistory,
    setSelection,
    setActiveVertebra,
    clearSelection,
    toggleInvert,
    toggleOverlay,
    toggleCrosshair,
    toggleOnionSkin,
  };
}