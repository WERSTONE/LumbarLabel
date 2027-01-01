import { useCallback, useEffect } from 'react';
import {
  ApiError,
  errorMessage,
  fetchContext,
  fetchFrames,
  fetchHistory,
  fetchSeries,
  fetchSubjects,
  redoHistory,
  updateDataRoot,
  undoHistory,
} from '../../api/client';
import type { ContextResponse, FrameInfo, Vertebra } from '../../api/types';
import {
  frameDraftCounts,
  normalizeContext,
  normalizeRepeatIds,
  updateFrameStatus,
} from '../../state';
import {
  frameSignatureHas,
  normalizeFrameList,
  normalizeSeriesList,
  normalizeSubjects,
} from './helpers';
import type { useAppCore } from './useAppCore';

type AppCore = ReturnType<typeof useAppCore>;

export function useFrameNavigation(core: AppCore) {
  const {
    subjectRef, seriesRef, frameRef, framesRef, contextRef, selectedRef,
    candidateRef, templateDraftRef, templateChoicesRef, activeRepeatRef, busyRef,
    subjectTokenRef, framesTokenRef, contextTokenRef, rootTokenRef,
    setSubjects, setDataRoot,
    setSubject, setSeriesList, setSeries, setFrames, setFrame,
    setContext, setPhase, setBootError, setBootErrorStatus, setLoadingSubjects,
    setFramesLoading, setFramesError, setContextLoading, setContextError,
    setSelected, setTemplateChoices, setBranches, setImageNonce,
    showToast, beginBusy, endBusy, applyBranches, applyHistory,
    applyCandidate, applyTemplateDraft, setRepeatState, setRepeatIdsBoth,
    setSelection, setActiveVertebra,
  } = core;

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
        setRepeatIdsBoth(normalizeRepeatIds(normalized.repeat_ids));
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
      setRepeatState(null);
      setRepeatIdsBoth([]);
      applyBranches([]);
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
    [
      applyBranches,
      applyCandidate,
      applyHistory,
      clearOpenFrame,
      loadFramesFor,
      setRepeatIdsBoth,
      setRepeatState,
    ],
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
      const retryDelays = [
        350, 500, 700, 900, 1200, 1500, 2000, 2500, 3000, 3000, 3000, 3500,
        3500, 4000,
      ];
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
      setDataRoot(response.data_root ?? null);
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

  const changeDataRoot = useCallback(
    async (path: string): Promise<void> => {
      const trimmed = path.trim();
      if (!trimmed) throw new Error('数据目录不能为空');
      const response = await updateDataRoot(trimmed);
      setDataRoot(response.data_root);
      subjectRef.current = null;
      setSubject(null);
      seriesRef.current = null;
      setSeries(null);
      framesRef.current = [];
      setFrames([]);
      clearOpenFrame();
      applyCandidate(null);
      applyTemplateDraft(null);
      setRepeatState(null);
      setRepeatIdsBoth([]);
      setBranches([]);
      templateChoicesRef.current = {};
      setTemplateChoices({});
      await initialize();
    },
    [
      applyCandidate,
      applyTemplateDraft,
      clearOpenFrame,
      initialize,
      setRepeatIdsBoth,
      setRepeatState,
      setTemplateChoices,
    ],
  );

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
    async (
      seriesName: string,
      frameName: string,
      repeatOverride?: string | null,
    ): Promise<ContextResponse | null> => {
      const subjectName = subjectRef.current;
      if (!subjectName) return null;
      const repeat =
        repeatOverride !== undefined ? repeatOverride : activeRepeatRef.current;
      const seriesChanged = seriesName !== seriesRef.current;
      framesTokenRef.current += 1;
      contextTokenRef.current += 1;
      applyCandidate(null);
      applyTemplateDraft(null);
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
            repeat: repeat ?? undefined,
          });
          if (token !== framesTokenRef.current) return null;
          const list = normalizeFrameList(response.frames);
          framesRef.current = list;
          setFrames(list);
          setFramesLoading(false);
          if (!list.some((item) => item.name === frameName)) return null;
          frameRef.current = frameName;
          setFrame(frameName);
          const loaded = await loadContextFor(subjectName, seriesName, frameName, {
            repeat,
            preserveSelection: false,
          });
          if (loaded && (activeRepeatRef.current ?? null) !== (repeat ?? null)) {
            setRepeatState(repeat ?? null);
          }
          return loaded;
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
      const loaded = await loadContextFor(subjectName, seriesName, frameName, {
        repeat,
        preserveSelection: false,
      });
      if (loaded && (activeRepeatRef.current ?? null) !== (repeat ?? null)) {
        setRepeatState(repeat ?? null);
      }
      return loaded;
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
      } else {
        setSelection(null);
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
      setRepeatIdsBoth(normalizeRepeatIds(normalized.repeat_ids));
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
    async (direction: 'undo' | 'redo'): Promise<boolean> => {
      if (busyRef.current) return false;
      if (candidateRef.current || templateDraftRef.current) {
        showToast('请先完成或取消当前操作，再撤销/重做', 'error');
        return false;
      }
      const subjectName = subjectRef.current;
      if (!subjectName) return false;
      if (!beginBusy(direction)) return false;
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
        return true;
      } catch (error) {
        const message = errorMessage(error);
        showToast(
          `${direction === 'undo' ? '撤销' : '重做'}失败：${message}`,
          'error',
        );
        return false;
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

  return {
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
    loadContextFor,
    stepFrameInternal,
    refreshFrameListOnly,
    undo,
    redo,
    refreshHistory,
  };
}