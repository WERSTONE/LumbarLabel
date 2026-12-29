import { useCallback, useEffect } from 'react';
import {
  createTemplate,
  deleteTemplate as deleteTemplateApi,
  safeErrorMessage,
  fetchGuidanceSuggestion,
  saveMeasurement,
  trySelectTemplate,
} from '../../api/client';
import type {
  ContextResponse,
  Point,
  TemplateVariant,
  Transform,
  Vertebra,
} from '../../api/types';
import {
  normalizeSourcePath,
  parseTemplateSource,
  resolveTemplateVariant,
  templateArcEndpoints,
  variantLabel,
  type Candidate,
  type TemplateChoice,
  type TemplateDraft,
} from '../../state';
import { candidateGuidanceKey, transformKey } from './helpers';
import type { useAppCore } from './useAppCore';
import type { useFrameNavigation } from './useFrameNavigation';

type AppCore = ReturnType<typeof useAppCore>;
type FrameNavigation = ReturnType<typeof useFrameNavigation>;

export function useTemplateActions(core: AppCore, nav: FrameNavigation) {
  const {
    candidateRef, templateDraftRef, templateChoicesRef, lastTransformsRef,
    subjectRef, seriesRef, frameRef, vertebraRef, selectedRef, contextRef,
    busyRef, guidanceRef, activeRepeatRef,
    candidate, templateDraft, busy, subject, series, frame,
    setCandidate, setTemplateDraft, setGuidance, setTemplateChoices,
    showToast, beginBusy, endBusy, applyCandidate, applyTemplateDraft,
    setActiveVertebra, setSelection,
  } = core;
  const { loadContextFor, openSeriesFrame } = nav;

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
    (
      variant: TemplateVariant,
      level: Vertebra,
      sourceImage: string,
      jumpedToSource = false,
    ) => {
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
        `${
          jumpedToSource ? `已跳转到模板来源帧 ${sourceImage}；` : ''
        }编辑 ${level} 模板：${variantLabel(variant)} · 拖顶点 / Tab 切换弧段 / F 反转 / 回车保存`,
        'info',
      );
    },
    [applyTemplateDraft, setActiveVertebra, setSelection, showToast],
  );

  const startNewTemplate = useCallback(
    (explicitVertebra?: Vertebra) => {
      if (activeRepeatRef.current) {
        showToast('盲标模式下不可修改共享模板，请先退出盲标', 'error');
        return;
      }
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
      if (activeRepeatRef.current) {
        showToast('盲标模式下不可修改共享模板，请先退出盲标', 'error');
        return;
      }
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
          loaded = await openSeriesFrame(targetSeries, targetFrame, null);
        }
        if (!loaded) {
          showToast(`无法打开模板来源帧：${targetFrame}`, 'error');
          return;
        }
        const sourceImage = `${targetSeries}/${targetFrame}`;
        beginEditDraft(template, level, sourceImage, !sameFrame);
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
      showToast(`保存模板失败：${safeErrorMessage(error)}`, 'error');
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
      if (activeRepeatRef.current) {
        return '盲标模式下不可修改共享模板，请先退出盲标。';
      }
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
        const message = safeErrorMessage(error);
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

  const flipAction = useCallback(
    async (options?: { overwriteConfirmed?: boolean }): Promise<string | null> => {
      const draft = templateDraftRef.current;
      if (draft) {
        mutateDraft((current) => {
          current.sign = -current.sign;
          return current;
        });
        return null;
      }
      const cand = candidateRef.current;
      if (cand) {
        const next: Candidate = { ...cand, sign: -cand.sign };
        candidateRef.current = next;
        setCandidate(next);
        return null;
      }
      if (busyRef.current) return '正在处理其他操作，请稍候。';
      const level = selectedRef.current;
      const ctxData = contextRef.current;
      const subjectName = subjectRef.current;
      const seriesName = seriesRef.current;
      const frameName = frameRef.current;
      if (!level || !ctxData || !subjectName || !seriesName || !frameName) return null;
      const measurement = ctxData.frame_detail?.vertebrae?.[level];
      if (!measurement) {
        showToast('请先选择已标注椎体', 'info');
        return null;
      }
      if (
        measurement.direction_status != null &&
        measurement.direction_status !== 'measured'
      ) {
        showToast('该椎体方向缺失，无法反转；请先清除方向缺失', 'error');
        return null;
      }
      if (!measurement.transform) {
        showToast('缺少模板变换信息，无法反转方向', 'error');
        return null;
      }
      const confirmed = measurement.review_state === 'confirmed';
      if (confirmed && !options?.overwriteConfirmed) {
        return '覆盖已确认标注前需要显式确认。';
      }
      if (!beginBusy('flip')) return '正在处理其他操作，请稍候。';
      try {
        await saveMeasurement({
          subject: subjectName,
          series: seriesName,
          frame: frameName,
          vertebra: level,
          transform: { ...measurement.transform },
          sign: -measurement.sign,
          template_version: measurement.template_version ?? 1,
          template_source: measurement.template_source ?? '',
          review_state: measurement.review_state ?? 'confirmed',
          source: 'web',
          overwrite_confirmed: confirmed ? true : undefined,
          repeat: activeRepeatRef.current ?? undefined,
        });
        const reloaded = await loadContextFor(subjectName, seriesName, frameName, {
          preserveSelection: true,
        });
        if (reloaded) showToast(`${level} 方向已反转`, 'success');
        else showToast('方向已保存，但重新载入上下文失败', 'error');
        return null;
      } catch (error) {
        const message = safeErrorMessage(error);
        showToast(`反转失败：${message}`, 'error');
        return message;
      } finally {
        endBusy();
      }
    },
    [beginBusy, endBusy, loadContextFor, mutateDraft, showToast],
  );


  return {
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
  };
}