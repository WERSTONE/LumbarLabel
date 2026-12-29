import { useCallback } from 'react';
import {
  ApiError,
  clearMissing as clearMissingApi,
  confirmMeasurements,
  deleteMeasurement,
  safeErrorMessage,
  markMissing,
  saveMeasurement,
} from '../../api/client';
import type { Vertebra } from '../../api/types';
import type { useAppCore } from './useAppCore';
import type { useFrameNavigation } from './useFrameNavigation';

type AppCore = ReturnType<typeof useAppCore>;
type FrameNavigation = ReturnType<typeof useFrameNavigation>;

export function usePersistenceActions(core: AppCore, nav: FrameNavigation) {
  const {
    candidateRef, templateDraftRef, busyRef, subjectRef, seriesRef, frameRef,
    selectedRef, contextRef, vertebraRef, activeRepeatRef,
    showToast, beginBusy, endBusy, rememberTransform, applyCandidate,
    setActiveVertebra, setSelection,
  } = core;
  const { loadContextFor, stepFrameInternal } = nav;

  const saveDraft = useCallback(
    async (advance = false): Promise<void> => {
      const cand = candidateRef.current;
      const subjectName = subjectRef.current;
      const seriesName = seriesRef.current;
      const frameName = frameRef.current;
      if (!cand || !subjectName || !seriesName || !frameName) return;
      if (cand.stage !== 'transform') {
        showToast('请先在画布上单击定位模板中心，再保存草稿', 'info');
        return;
      }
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
          showToast('草稿已保存，但重新载入当前帧失败', 'error');
        }
      } catch (error) {
        const detail = `${error instanceof ApiError ? error.message : ''} ${error instanceof ApiError ? error.detail : ''}`;
        const message =
          error instanceof ApiError && error.status === 409 && !/外部修改|external|stale/i.test(detail)
            ? '该椎体已有已确认记录，草稿不能直接覆盖；请使用“确认”覆盖并确认，或先取消编辑。'
            : safeErrorMessage(error);
        showToast(`保存草稿失败：${message}`, 'error');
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
    async (
      advance = false,
      options?: { overwriteConfirmed?: boolean },
    ): Promise<void> => {
      if (busyRef.current) return;
      const subjectName = subjectRef.current;
      const seriesName = seriesRef.current;
      const frameName = frameRef.current;
      if (!subjectName || !seriesName || !frameName) return;
      const cand = candidateRef.current;

      if (cand) {
        if (cand.stage !== 'transform') {
          showToast('请先在画布上单击定位模板中心，再确认', 'info');
          return;
        }
        const existing = contextRef.current?.frame_detail?.vertebrae?.[cand.vertebra];
        const existingMissing = contextRef.current?.frame_detail?.missing?.[cand.vertebra];
        const existingConfirmed =
          existing?.review_state === 'confirmed' ||
          existingMissing?.review_state === 'confirmed';
        if (existingConfirmed && !options?.overwriteConfirmed) {
          showToast('覆盖已确认记录前需要再次确认', 'info');
          return;
        }
        if (!beginBusy('confirm')) return;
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
              overwrite_confirmed: true,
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
            showToast('已确认，但重新载入当前帧失败', 'error');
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
            showToast(`草稿已保存，但确认失败：${safeErrorMessage(error)}`, 'error');
          } else {
            showToast(`确认失败：${safeErrorMessage(error)}`, 'error');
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
        else showToast('已确认，但重新载入当前帧失败', 'error');
      } catch (error) {
        showToast(`确认失败：${safeErrorMessage(error)}`, 'error');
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
      else showToast('已确认，但重新载入当前帧失败', 'error');
    } catch (error) {
      showToast(`确认整帧失败：${safeErrorMessage(error)}`, 'error');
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
      else showToast('已删除，但重新载入当前帧失败', 'error');
    } catch (error) {
      showToast(`删除失败：${safeErrorMessage(error)}`, 'error');
    } finally {
      endBusy();
    }
  }, [beginBusy, endBusy, loadContextFor, setSelection, showToast]);

  const submitMissing = useCallback(
    async (
      payload: {
        reason: string;
        note: string;
        position: string;
        direction: string;
      },
      options?: { reviewState?: 'draft' | 'confirmed'; overwriteConfirmed?: boolean },
    ): Promise<string | null> => {
      if (templateDraftRef.current) return '请先保存或取消模板编辑，再修改可见性。';
      const subjectName = subjectRef.current;
      const seriesName = seriesRef.current;
      const frameName = frameRef.current;
      const level = vertebraRef.current;
      if (!subjectName || !seriesName || !frameName) {
        return '没有可用的当前帧。';
      }
      const detail = contextRef.current?.frame_detail;
      const existingConfirmed =
        detail?.vertebrae?.[level]?.review_state === 'confirmed' ||
        detail?.missing?.[level]?.review_state === 'confirmed';
      if (existingConfirmed && !options?.overwriteConfirmed) {
        return '修改已确认记录前需要再次确认覆盖。';
      }
      if (!beginBusy('missing')) return '正在处理其他操作，请稍候。';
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
          review_state: options?.reviewState ?? 'confirmed',
          overwrite_confirmed: options?.overwriteConfirmed ? true : undefined,
          repeat: activeRepeatRef.current ?? undefined,
        });
        setSelection(level);
        const reloaded = await loadContextFor(subjectName, seriesName, frameName, {
          preserveSelection: true,
        });
        if (!reloaded) {
          const message = '可见性已保存，但重新载入当前帧失败。';
          showToast(message, 'error');
          return message;
        }
        const fullMissing = payload.position !== 'measured';
        const directionMissing = payload.direction !== 'measured';
        const stateLabel = options?.reviewState === 'draft' ? '（草稿）' : '（已确认）';
        showToast(
          fullMissing
            ? `${level} 已标记整椎缺失${stateLabel}`
            : directionMissing
              ? `${level} 方向已设为缺失${stateLabel}`
              : `${level} 可见性已更新${stateLabel}`,
          'success',
        );
        return null;
      } catch (error) {
        const message = safeErrorMessage(error);
        showToast(`更新可见性失败：${message}`, 'error');
        return message;
      } finally {
        endBusy();
      }
    },
    [beginBusy, endBusy, loadContextFor, setSelection, showToast],
  );

  const clearMissing = useCallback(
    async (
      level: Vertebra,
      options?: { overwriteConfirmed?: boolean },
    ): Promise<string | null> => {
      const detail = contextRef.current?.frame_detail;
      const existingConfirmed =
        detail?.vertebrae?.[level]?.review_state === 'confirmed' ||
        detail?.missing?.[level]?.review_state === 'confirmed';
      if (existingConfirmed && !options?.overwriteConfirmed) {
        return '清除已确认记录前需要再次确认覆盖。';
      }
      const subjectName = subjectRef.current;
      const seriesName = seriesRef.current;
      const frameName = frameRef.current;
      if (!subjectName || !seriesName || !frameName) {
        return '没有可用的当前帧。';
      }
      if (!beginBusy('missing')) return '正在处理其他操作，请稍候。';
      try {
        await clearMissingApi({
          subject: subjectName,
          series: seriesName,
          frame: frameName,
          vertebra: level,
          overwrite_confirmed: options?.overwriteConfirmed ? true : undefined,
          repeat: activeRepeatRef.current ?? undefined,
        });
        setSelection(level);
        const reloaded = await loadContextFor(subjectName, seriesName, frameName, {
          preserveSelection: true,
        });
        if (!reloaded) {
          const message = '可见性已清除，但重新载入当前帧失败。';
          showToast(message, 'error');
          return message;
        }
        showToast(`${level} 缺失记录已清除`, 'success');
        return null;
      } catch (error) {
        const message = safeErrorMessage(error);
        showToast(`清除缺失失败：${message}`, 'error');
        return message;
      } finally {
        endBusy();
      }
    },
    [beginBusy, endBusy, loadContextFor, setSelection, showToast],
  );

  return {
    saveDraft,
    confirmCurrent,
    confirmFrame,
    deleteSelected,
    submitMissing,
    clearMissing,
  };
}