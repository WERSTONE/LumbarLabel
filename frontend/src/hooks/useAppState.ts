import { useMemo } from 'react';
import type { Measurement, MissingRecord, TemplateVariant } from '../api/types';
import { buildTemplateDraftGeometry } from '../geometry';
import {
  frameStats,
  isTemplateMismatch,
  resolveTemplateVariant,
} from '../state';
import { useAppCore } from './appState/useAppCore';
import { useFrameNavigation } from './appState/useFrameNavigation';
import { usePersistenceActions } from './appState/usePersistenceActions';
import { useTemplateActions } from './appState/useTemplateActions';
import { useWorkflowActions } from './appState/useWorkflowActions';

export type { Candidate, LabelMode, TemplateChoice, TemplateDraft } from '../state';
export type { AppPhase, ToastTone, ToastState } from './appState/helpers';

export function useAppState() {
  const core = useAppCore();
  const nav = useFrameNavigation(core);
  const templates = useTemplateActions(core, nav);
  const persistence = usePersistenceActions(core, nav);
  const workflows = useWorkflowActions(core, nav);

  const {
    subjects,
    dataRoot,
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
    vertebra,
    selected,
    candidate,
    templateChoices,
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
    activeRepeat,
    repeatIds,
    branches,
    clearSelection,
    toggleInvert,
    toggleOverlay,
    toggleCrosshair,
    toggleOnionSkin,
    setLabelMode,
    setImageMode,
    showToast,
    dismissToast,
  } = core;

  const {
    initialize,
    changeDataRoot,
    selectSubject,
    selectSeries,
    selectFrame,
    navigateFrame,
    retryFrames,
    retryContext,
    reloadFrame,
    selectVertebra,
    selectMeasurement,
    openSeriesFrame,
    undo,
    redo,
  } = nav;

  const {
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
    applyGuidance,
    dismissGuidance,
  } = templates;

  const {
    saveDraft,
    confirmCurrent,
    confirmFrame,
    deleteSelected,
    submitMissing,
    clearMissing,
  } = persistence;

  const {
    refreshRepeatIds,
    selectRepeat,
    startRepeat,
    getRepeatCompare,
    getRepeatAggregate,
    batchApply,
    batchPreview,
    carryPrevious,
    deleteRepeat,
    refreshBranches,
    saveBranch,
    deleteBranch,
    runQc,
    jumpToQcIssue,
    jumpToAgentResult,
    exportData,
    runExportSummary,
  } = workflows;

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
    dataRoot,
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
    changeDataRoot,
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
    batchPreview,
    carryPrevious,
    deleteRepeat,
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
