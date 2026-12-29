import { useCallback } from 'react';
import {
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
  saveBranch as saveBranchApi,
} from '../../api/client';
import {
  VERTEBRAE,
  type BranchRecord,
  type ExportFormat,
  type ExportSummary,
  type QCIssue,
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
} from '../../state';
import { countOf, frameSignatureHas, normalizeFrameList } from './helpers';
import type { useAppCore } from './useAppCore';
import type { useFrameNavigation } from './useFrameNavigation';

type AppCore = ReturnType<typeof useAppCore>;
type FrameNavigation = ReturnType<typeof useFrameNavigation>;

export function useWorkflowActions(core: AppCore, nav: FrameNavigation) {
  const {
    candidateRef, templateDraftRef, busyRef, subjectRef, seriesRef, frameRef,
    framesRef, contextRef, activeRepeatRef, repeatIdsRef, branchesRef,
    setSeries, setFrames, setFrame, setContext, setContextError,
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

  return {
    refreshRepeatIds,
    selectRepeat,
    startRepeat,
    getRepeatCompare,
    getRepeatAggregate,
    batchApply,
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