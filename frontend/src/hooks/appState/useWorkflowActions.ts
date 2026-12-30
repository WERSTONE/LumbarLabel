import { useCallback } from 'react';
import {
  ApiError,
  batchApplyMeasurements,
  carryPreviousFrame,
  deleteBranch as deleteBranchApi,
  deleteRepeat as deleteRepeatApi,
  downloadExport,
  errorMessage,
  fetchBranches,
  fetchExportSummary,
  fetchFrames,
  fetchQc,
  fetchRepeatAggregate,
  fetchRepeatCompare,
  fetchRepeats,
  fetchSeries,
  previewBatchApply,
  safeErrorMessage,
  saveBranch as saveBranchApi,
} from '../../api/client';
import {
  VERTEBRAE,
  type BatchPreviewResponse,
  type BranchRecord,
  type ExportFormat,
  type ExportScope,
  type ExportSummary,
  type QCIssue,
  type QCResponse,
  type RepeatAggregateResponse,
  type RepeatCompareResponse,
  type Vertebra,
} from '../../api/types';
import {
  frameDraftCounts,
  normalizeBranches,
  normalizeRepeatIds,
  repeatScopeSuffix,
  updateFrameStatus,
  validateRepeatId,
} from '../../state';
import {
  countOf,
  frameSignatureHas,
  normalizeFrameList,
  normalizeSeriesList,
} from './helpers';
import type { useAppCore } from './useAppCore';
import type { useFrameNavigation } from './useFrameNavigation';

type AppCore = ReturnType<typeof useAppCore>;
type FrameNavigation = ReturnType<typeof useFrameNavigation>;

export function useWorkflowActions(core: AppCore, nav: FrameNavigation) {
  const {
    candidateRef, templateDraftRef, busyRef, subjectRef, seriesRef, frameRef,
    framesRef, contextRef, selectedRef, activeRepeatRef, repeatIdsRef, branchesRef,
    subjectTokenRef, framesTokenRef, contextTokenRef,
    setSubject, setSeriesList, setSeries, setFrames, setFrame, setContext, setContextError,
    setFramesLoading, setFramesError,
    showToast, beginBusy, endBusy, applyCandidate, applyTemplateDraft,
    applyHistory, applyBranches, setRepeatState, setRepeatIdsBoth,
    setActiveVertebra, setSelection,
  } = core;
  const {
    loadContextFor,
    openSeriesFrame,
    refreshFrameListOnly,
    refreshHistory,
  } = nav;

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
        const undoHint = response.history?.can_undo ? '；可用撤销恢复' : '';
        showToast(
          `已删除盲标副本 ${repeatId}（${response.deleted} 帧）${undoHint}`,
          'success',
        );
        return null;
      } catch (error) {
        const notFound =
          (error instanceof ApiError && error.status === 404) ||
          /repeat not found|not found/i.test(errorMessage(error));
        if (notFound) {
          const subjectName = subjectRef.current;
          const wasActive = activeRepeatRef.current === repeatId;
          setRepeatIdsBoth(repeatIdsRef.current.filter((item) => item !== repeatId));
          if (wasActive) {
            setRepeatState(null);
            const seriesName = seriesRef.current;
            const frameName = frameRef.current;
            if (subjectName && seriesName && frameName) {
              await loadContextFor(subjectName, seriesName, frameName, {
                repeat: null,
                preserveSelection: false,
              });
              await refreshFrameListOnly(subjectName, seriesName, null);
            }
          }
          showToast(`副本 ${repeatId} 不存在，已从列表移除`, 'info');
          return null;
        }
        const message = safeErrorMessage(error);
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
      void (async () => {
        if (!beginBusy('repeat-switch')) return;
        try {
          const loaded = await loadContextFor(subjectName, seriesName, frameName, {
            repeat: normalized,
            preserveSelection: false,
          });
          if (!loaded) {
            setContextError(null);
            showToast(
              normalized
                ? `切换盲标 ${normalized} 失败，已保留原状态`
                : '返回主标注失败，已保留原状态',
              'error',
            );
            return;
          }
          setRepeatState(normalized);
          applyCandidate(null);
          applyTemplateDraft(null);
          setSelection(null);
          await refreshFrameListOnly(subjectName, seriesName, normalized);
          showToast(
            normalized ? `已切换到盲标 ${normalized}` : '已返回主标注',
            'success',
          );
        } finally {
          endBusy();
        }
      })();
    },
    [
      applyCandidate,
      applyTemplateDraft,
      beginBusy,
      endBusy,
      loadContextFor,
      refreshFrameListOnly,
      setContextError,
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
      const validation = validateRepeatId(rawId);
      if (validation) return validation;
      const id = rawId.trim();
      const subjectName = subjectRef.current;
      const seriesName = seriesRef.current;
      const frameName = frameRef.current;
      if (!subjectName || !seriesName || !frameName) return '没有可用的当前帧。';
      if (!beginBusy('repeat-start')) return '正在处理其他操作，请稍候。';
      try {
        const loaded = await loadContextFor(subjectName, seriesName, frameName, {
          repeat: id,
          preserveSelection: false,
        });
        if (!loaded) {
          setContextError(null);
          return '进入盲标失败，请检查盲标编号后重试。';
        }
        setRepeatState(id);
        applyCandidate(null);
        applyTemplateDraft(null);
        setSelection(null);
        await refreshFrameListOnly(subjectName, seriesName, id);
        showToast(`已进入盲标 ${id}（与主标注隔离）`, 'success');
        return null;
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
      refreshFrameListOnly,
      setContextError,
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
        showToast(`盲标对比失败：${safeErrorMessage(error)}`, 'error');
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
      showToast(`盲标汇总失败：${safeErrorMessage(error)}`, 'error');
      throw error;
    }
  }, [showToast]);

  const batchApply = useCallback(
    async (
      level: Vertebra,
      count: number,
      allTemplates = false,
      overwriteDrafts = false,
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
          overwrite_drafts: overwriteDrafts,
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
        const overwritten = countOf(response.overwritten) ?? 0;
        const skipped = countOf(response.skipped) ?? 0;
        const failed = countOf(response.failed) ?? 0;
        const parts = [`生成 ${created} 帧草稿`];
        if (overwritten > 0) parts.push(`覆盖 ${overwritten} 条已有草稿`);
        if (skipped) parts.push(`跳过 ${skipped}`);
        if (failed) parts.push(`失败 ${failed}`);
        showToast(
          `批量应用${
            allTemplates ? '全部模板' : ` ${level}`
          }${repeatScopeSuffix(repeat)}：${parts.join('，')}`,
          created > 0 || overwritten > 0 ? 'success' : 'info',
        );
        return null;
      } catch (error) {
        const message = safeErrorMessage(error);
        showToast(`批量应用失败${repeatScopeSuffix(activeRepeatRef.current)}：${message}`, 'error');
        return message;
      } finally {
        endBusy();
      }
    },
    [beginBusy, endBusy, loadContextFor, showToast],
  );

  const batchPreview = useCallback(
    async (
      level: Vertebra,
      count: number,
      allTemplates = false,
      overwriteDrafts = false,
    ): Promise<BatchPreviewResponse> => {
      const subjectName = subjectRef.current;
      const seriesName = seriesRef.current;
      const frameName = frameRef.current;
      if (!subjectName || !seriesName || !frameName) {
        throw new Error('没有可用的当前帧。');
      }
      const rounded = Math.trunc(count);
      if (!Number.isFinite(rounded) || rounded < 1 || rounded > 50) {
        throw new Error('后续帧数需在 1–50 之间。');
      }
      try {
        return await previewBatchApply({
          subject: subjectName,
          series: seriesName,
          frame: frameName,
          vertebra: level,
          count: rounded,
          repeat: activeRepeatRef.current ?? undefined,
          all_templates: allTemplates,
          overwrite_drafts: overwriteDrafts,
        });
      } catch (error) {
        throw new Error(safeErrorMessage(error));
      }
    },
    [],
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
              : `上一帧没有可沿用的测量标注${repeatScopeSuffix(repeat)}`
            : `已沿用上一帧测量标注${repeatScopeSuffix(repeat)}`,
          created === 0 ? 'info' : 'success',
        );
      } else {
        showToast('已沿用上一帧，但重新载入当前帧失败', 'error');
      }
      return null;
    } catch (error) {
      const message = safeErrorMessage(error);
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
        const message = safeErrorMessage(error);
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
        const message = safeErrorMessage(error);
        showToast(`删除分支失败：${message}`, 'error');
        return message;
      } finally {
        endBusy();
      }
    },
    [applyBranches, beginBusy, endBusy, refreshHistory, showToast],
  );

  const runQc = useCallback(
    async (params?: { series?: string; limit?: number }): Promise<QCResponse> => {
      const subjectName = subjectRef.current;
      if (!subjectName) throw new Error('没有当前对象。');
      try {
        return await fetchQc({
          subject: subjectName,
          series: params?.series,
          repeat: activeRepeatRef.current ?? undefined,
          limit: params?.limit ?? 1000,
        });
      } catch (error) {
        showToast(`载入可疑帧失败：${safeErrorMessage(error)}`, 'error');
        throw error;
      }
    },
    [showToast],
  );

  const jumpToQcIssue = useCallback(
    async (issue: QCIssue): Promise<void> => {
      if (candidateRef.current || templateDraftRef.current) {
        showToast('请先完成或取消当前操作，再跳转到可疑帧', 'error');
        return;
      }
      if (!beginBusy('qc-jump')) return;
      try {
        const loaded = await openSeriesFrame(
          issue.series,
          issue.frame,
          activeRepeatRef.current,
        );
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
      subject?: string;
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
        const currentSubject = subjectRef.current;
        if (!currentSubject) return;
        const targetSubject = target.subject ?? currentSubject;
        const targetRepeat = target.repeat ?? null;
        const targetSeries = target.series || seriesRef.current;
        if (!targetSeries) return;
        // Prefetch before mutating the workspace so a failed jump leaves the
        // current view intact instead of a stuck loading/empty state.
        let nextSeriesList: ReturnType<typeof normalizeSeriesList> | null = null;
        if (targetSubject !== currentSubject) {
          const seriesResponse = await fetchSeries(targetSubject);
          nextSeriesList = normalizeSeriesList(seriesResponse.series);
        }
        const framesResponse = await fetchFrames({
          subject: targetSubject,
          series: targetSeries,
          offset: 0,
          limit: 5000,
          repeat: targetRepeat ?? undefined,
        });
        const list = normalizeFrameList(framesResponse.frames);
        const match = list.find(
          (item) => item.name === target.frame || item.stem === target.frame,
        );
        if (!match) {
          showToast(`无法跳转：未找到帧 ${target.frame}`, 'error');
          return;
        }
        const frameName = match.name;
        // Invalidate any in-flight navigation before committing the jump.
        subjectTokenRef.current += 1;
        framesTokenRef.current += 1;
        contextTokenRef.current += 1;
        if (nextSeriesList) {
          setSeriesList(nextSeriesList);
          subjectRef.current = targetSubject;
          setSubject(targetSubject);
        }
        if (targetSeries !== seriesRef.current) {
          seriesRef.current = targetSeries;
          setSeries(targetSeries);
        }
        applyCandidate(null);
        applyTemplateDraft(null);
        framesRef.current = list;
        setFrames(list);
        setFramesLoading(false);
        setFramesError(null);
        frameRef.current = frameName;
        setFrame(frameName);
        contextRef.current = null;
        setContext(null);
        setContextError(null);
        selectedRef.current = null;
        setSelection(null);
        const loaded = await loadContextFor(targetSubject, targetSeries, frameName, {
          repeat: targetRepeat,
          preserveSelection: false,
        });
        if (!loaded) {
          showToast('无法跳转到该结果', 'error');
          return;
        }
        if (targetRepeat !== (activeRepeatRef.current ?? null)) {
          setRepeatState(targetRepeat);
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
        setFramesLoading(false);
        showToast(`跳转失败：${safeErrorMessage(error)}`, 'error');
      } finally {
        endBusy();
      }
    },
    [
      applyCandidate,
      applyTemplateDraft,
      beginBusy,
      contextTokenRef,
      endBusy,
      framesTokenRef,
      subjectTokenRef,
      loadContextFor,
      setActiveVertebra,
      setContext,
      setContextError,
      setFrames,
      setFramesError,
      setFramesLoading,
      setRepeatIdsBoth,
      setRepeatState,
      setSelection,
      setSeries,
      setSeriesList,
      setSubject,
      showToast,
    ],
  );

  const exportData = useCallback(
    async (
      format: ExportFormat,
      confirmedOnly = false,
      scope?: ExportScope,
    ): Promise<string | null> => {
      if (activeRepeatRef.current) {
        const message = '盲标模式下不可导出主标注，请先退出盲标';
        showToast(message, 'info');
        return message;
      }
      const subjectName = subjectRef.current;
      if (!subjectName) return '没有当前对象。';
      if (!beginBusy('export')) return '正在处理其他操作，请稍候。';
      try {
        const { blob, filename } = await downloadExport(
          subjectName,
          format,
          confirmedOnly,
          scope,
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
        const message = safeErrorMessage(error);
        showToast(`导出失败：${message}`, 'error');
        return message;
      } finally {
        endBusy();
      }
    },
    [beginBusy, endBusy, showToast],
  );

  const runExportSummary = useCallback(
    async (scope?: ExportScope): Promise<ExportSummary> => {
      const subjectName = subjectRef.current;
      if (!subjectName) throw new Error('没有当前对象。');
      try {
        return await fetchExportSummary(subjectName, scope);
      } catch (error) {
        showToast(`导出前统计失败：${safeErrorMessage(error)}`, 'error');
        throw error;
      }
    },
    [showToast],
  );

  return {
    refreshRepeatIds,
    selectRepeat,
    startRepeat,
    getRepeatCompare,
    getRepeatAggregate,
    batchApply,
    batchPreview,
    carryPrevious,
    deleteRepeat: deleteRepeatCopy,
    refreshBranches,
    saveBranch,
    deleteBranch,
    runQc,
    jumpToQcIssue,
    jumpToAgentResult,
    exportData,
    runExportSummary,
  };
}