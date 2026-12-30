import { useMemo } from 'react';
import { VERTEBRAE, type ContextResponse, type GuidanceSuggestion, type Measurement, type MissingRecord, type Point, type TemplateVariant, type Vertebra } from '../api/types';
import {
  boundingBox,
  directionUnit,
  fmtSigned,
  wrapDeg,
  type TemplateDraftGeometry,
} from '../geometry';
import {
  formatMissingReason,
  FRAME_STATUS_LABELS,
  isTemplateMismatch,
  normalizeSourcePath,
  repeatScopeSuffix,
  resolveTemplateVariant,
  variantLabel,
  type Candidate,
  type FrameStats,
  type TemplateChoice,
  type TemplateDraft,
} from '../state';
import { Dropdown } from './Dropdown';
import { Icon } from './Icons';

interface InspectorProps {
  context: ContextResponse | null;
  vertebra: Vertebra;
  selected: Vertebra | null;
  candidate: Candidate | null;
  activeTemplate: TemplateVariant | null;
  variants: TemplateVariant[];
  templateChoice: TemplateChoice | null;
  templateChoices?: Partial<Record<Vertebra, TemplateChoice>>;
  frameStats: FrameStats;
  canPlaceTemplate: boolean;
  canSaveDraft: boolean;
  saveDraftDisabledReason?: string;
  canConfirm: boolean;
  canConfirmFrame: boolean;
  canDelete: boolean;
  canMissing: boolean;
  canEdit: boolean;
  canFlip: boolean;
  busy: string | null;
  guidance: (GuidanceSuggestion & { key: string }) | null;
  onApplyGuidance: () => void;
  onDismissGuidance: () => void;
  onSelectMeasurement: (vertebra: Vertebra) => void;
  onSelectVariant: (variant: TemplateVariant) => void;
  onPlaceTemplate: () => void;
  onEditSelected: () => void;
  onFlip: () => void;
  onSaveDraft: () => void;
  onConfirm: () => void;
  onConfirmFrame: () => void;
  onDelete: () => void;
  onMissing: () => void;
  templateDraft: TemplateDraft | null;
  templateDraftGeometry: TemplateDraftGeometry | null;
  onNewTemplate: () => void;
  onEditTemplate: () => void;
  onDeleteTemplate: () => void;
  onImportTemplate?: () => void;
  onOpenTemplateLibrary?: () => void;
  onToggleDraftArc: () => void;
  onRewindDraft: () => void;
  onSaveTemplate: () => void;
  onCancelDraft: () => void;
  canSaveTemplate: boolean;
  canBatch: boolean;
  canCarry: boolean;
  onBatchApply: () => void;
  onCarryPrevious: () => void;
  repeatId?: string | null;
}

function basename(path: string | undefined | null): string {
  if (!path) return '未知来源';
  return normalizeSourcePath(path).split('/').pop() || path;
}

function formatArea(value: number): string {
  if (!Number.isFinite(value)) return '—';
  return `${Math.round(value).toLocaleString('zh-CN')} px²`;
}

function measurementStateLabel(measurement: Measurement): string {
  const ai = Boolean(measurement.source?.toLowerCase().startsWith('llm'));
  if (measurement.review_state === 'draft') return ai ? 'AI 草稿' : '草稿';
  return ai ? 'AI 已确认' : '已确认';
}

function missingStateLabel(record: MissingRecord): string {
  const ai = Boolean(record.source?.toLowerCase().startsWith('llm'));
  if (record.review_state === 'draft') return ai ? 'AI 草稿' : '草稿';
  return ai ? 'AI 已确认' : '已确认';
}

function variantKey(variant: TemplateVariant): string {
  return `${variant.source_image}::${variant.version}`;
}

function TemplatePreview({ template, draft = false }: { template: TemplateVariant | null; draft?: boolean }) {
  if (!template || template.contour.length < 3) {
    return (
      <div className="template-preview template-preview-empty">
        <span>无模板</span>
      </div>
    );
  }
  const W = 304;
  const H = 92;
  const padding = 12;
  const box = boundingBox(template.contour);
  const spanX = Math.max(box.width, 1);
  const spanY = Math.max(box.height, 1);
  const scale = Math.min((W - padding * 2) / spanX, (H - padding * 2) / spanY);
  const ox = (W - spanX * scale) / 2 - box.minX * scale;
  const oy = (H - spanY * scale) / 2 - box.minY * scale;
  const map = (point: Point): [number, number] => [
    ox + point[0] * scale,
    oy + point[1] * scale,
  ];
  const contour = template.contour.map(map);
  const centroid = map(template.centroid);
  const arc = (template.endplate?.arc_points ?? []).map(map);
  const unit = directionUnit(template.angle_deg, template.sign);
  const arrowLength = 23;
  const tip: [number, number] = [
    centroid[0] + unit[0] * arrowLength,
    centroid[1] + unit[1] * arrowLength,
  ];
  const head = 7;
  const base: [number, number] = [tip[0] - unit[0] * head, tip[1] - unit[1] * head];
  const side: [number, number] = [-unit[1] * head * 0.48, unit[0] * head * 0.48];
  const arcStart = arc.length ? arc[0] : null;
  const arcEnd = arc.length ? arc[arc.length - 1] : null;
  const label = draft
    ? `${template.vertebra ?? ''} 模板草稿预览`
    : `${template.vertebra ?? ''} 模板预览 · v${template.version}`;

  return (
    <div className="template-preview">
      <svg
        viewBox={`0 0 ${W} ${H}`}
        className="template-preview-svg"
        role="img"
        aria-label={label}
      >
        <polygon
          points={contour.map(([x, y]) => `${x.toFixed(1)},${y.toFixed(1)}`).join(' ')}
          fill="rgba(100, 210, 255, 0.10)"
          stroke="#64d2ff"
          strokeWidth="1.7"
          strokeLinejoin="round"
        />
        {arc.length >= 2 ? (
          <>
            <polyline
              points={arc.map(([x, y]) => `${x.toFixed(1)},${y.toFixed(1)}`).join(' ')}
              fill="none"
              stroke="#ff9f0a"
              strokeWidth="3.4"
              strokeLinecap="round"
              strokeLinejoin="round"
            />
            {[arcStart, arcEnd].map((point, index) =>
              point ? (
                <circle
                  key={index}
                  cx={point[0]}
                  cy={point[1]}
                  r="3.4"
                  fill="#ff9f0a"
                  stroke="#1c1c1e"
                  strokeWidth="1.2"
                />
              ) : null,
            )}
          </>
        ) : null}
        <path
          d={`M${centroid[0] - 5} ${centroid[1]}H${centroid[0] + 5}M${centroid[0]} ${
            centroid[1] - 5
          }V${centroid[1] + 5}`}
          stroke="#ffd60a"
          strokeWidth="1.7"
          strokeLinecap="round"
        />
        <circle cx={centroid[0]} cy={centroid[1]} r="1.8" fill="#ffd60a" />
        <line
          x1={centroid[0]}
          y1={centroid[1]}
          x2={base[0]}
          y2={base[1]}
          stroke="#0a84ff"
          strokeWidth="2.1"
          strokeLinecap="round"
        />
        <polygon
          points={`${tip[0]},${tip[1]} ${base[0] + side[0]},${base[1] + side[1]} ${
            base[0] - side[0]
          },${base[1] - side[1]}`}
          fill="#0a84ff"
        />
      </svg>
      <div className="template-preview-caption">
        <span>
          {template.vertebra ?? '—'} · {draft ? '草稿' : `v${template.version}`}
        </span>
        <span className="template-preview-source" title={template.source_image}>
          {basename(template.source_image)}
        </span>
      </div>
    </div>
  );
}

export function Inspector({
  context,
  vertebra,
  selected,
  candidate,
  activeTemplate,
  variants,
  templateChoice,
  templateChoices = {},
  frameStats,
  canPlaceTemplate,
  canSaveDraft,
  saveDraftDisabledReason,
  canConfirm,
  canConfirmFrame,
  canDelete,
  canMissing,
  canEdit,
  canFlip,
  busy,
  guidance,
  onApplyGuidance,
  onDismissGuidance,
  onSelectMeasurement,
  onSelectVariant,
  onPlaceTemplate,
  onEditSelected,
  onFlip,
  onSaveDraft,
  onConfirm,
  onConfirmFrame,
  onDelete,
  onMissing,
  templateDraft,
  templateDraftGeometry,
  onNewTemplate,
  onEditTemplate,
  onDeleteTemplate,
  onImportTemplate,
  onOpenTemplateLibrary,
  onToggleDraftArc,
  onRewindDraft,
  onSaveTemplate,
  onCancelDraft,
  canSaveTemplate,
  canBatch,
  canCarry,
  onBatchApply,
  onCarryPrevious,
  repeatId = null,
}: InspectorProps) {
  const detail = context?.frame_detail;
  const vertebrae = detail?.vertebrae ?? {};
  const missing = detail?.missing ?? {};
  const selectedTemplate = useMemo(() => {
    if (!selected || !context) return null;
    const variants = context.templates?.[selected] ?? [];
    return resolveTemplateVariant(variants, templateChoices[selected] ?? null);
  }, [context, selected, templateChoices]);
  const selectedMeasurement = selected ? vertebrae[selected] ?? null : null;
  const selectedMissing = selected ? missing[selected] ?? null : null;
  const selectedMismatch = isTemplateMismatch(selectedMeasurement, selectedTemplate);
  const locked = Boolean(busy);
  const templatesLocked = Boolean(repeatId);
  const templateActionDisabled =
    templatesLocked || locked || Boolean(candidate) || Boolean(templateDraft);
  const templateActionTitle = (actionLabel: string) =>
    templatesLocked
      ? '盲标模式下不可修改共享模板，请先退出盲标'
      : locked || candidate || templateDraft
        ? `请先完成或取消当前操作，再${actionLabel}`
        : actionLabel;
  const saveDraftTitle =
    !canSaveDraft && saveDraftDisabledReason
      ? saveDraftDisabledReason
      : '保存草稿（不确认）';

  const readout = (() => {
    if (candidate) {
      const lam = candidate.transform.lam;
      const angle = wrapDeg(candidate.template.angle_deg + candidate.transform.phi_deg);
      const area = candidate.template.area_px2 * lam * lam;
      return {
        lam,
        angle,
        area,
        directionMissing: false,
        kind: 'candidate' as const,
      };
    }
    if (selectedMeasurement) {
      const lam = selectedMeasurement.transform?.lam ?? 1;
      const directionMissing =
        selectedMeasurement.direction_status != null &&
        selectedMeasurement.direction_status !== 'measured';
      return {
        lam,
        angle: selectedMeasurement.angle_deg,
        area: selectedMeasurement.area_px2,
        directionMissing,
        kind: 'measurement' as const,
      };
    }
    return null;
  })();

  const activeKey =
    activeTemplate != null ? variantKey(activeTemplate) : templateChoice ? `${templateChoice.source_image}::${templateChoice.version}` : '';
  const recordedRows = VERTEBRAE.filter(
    (level) => level in vertebrae || level in missing,
  );

  return (
    <aside className="inspector" aria-label="读数与属性检查器">
      <div className="inspector-scroll">
        <section className="card template-card" aria-label="当前模板">
          <div className="card-head">
            <h3 className="card-title">{templateDraft ? '模板编辑' : '当前模板'}</h3>
            <div className="card-head-right">
              <span className="chip chip-muted">{vertebra}</span>
              {templateDraft ? (
                <span
                  className={`chip ${
                    templateDraft.stage === 'ready'
                      ? 'chip-green'
                      : templateDraft.stage === 'endplate'
                        ? 'chip-yellow'
                        : 'chip-accent'
                  }`}
                >
                  {templateDraft.stage === 'contour'
                    ? '绘轮廓'
                    : templateDraft.stage === 'endplate'
                      ? '选终板'
                      : '可保存'}
                </span>
              ) : (
                <>
                  {onImportTemplate ? (
                    <button
                      type="button"
                      className="btn btn-xs template-action-btn template-import-btn"
                      disabled={templateActionDisabled}
                      title={templateActionTitle('从其他对象导入模板')}
                      onClick={onImportTemplate}
                    >
                      <Icon name="download" size={13} />
                      <span>导入</span>
                    </button>
                  ) : null}
                  {onOpenTemplateLibrary ? (
                    <button
                      type="button"
                      className="btn btn-xs template-action-btn template-library-btn"
                      disabled={templateActionDisabled}
                      title={templateActionTitle('打开共享模板库')}
                      onClick={onOpenTemplateLibrary}
                    >
                      <Icon name="folder" size={13} />
                      <span>模板库</span>
                    </button>
                  ) : null}
                  <button
                    type="button"
                    className="btn-icon-plain"
                    disabled={locked || Boolean(candidate) || templatesLocked}
                    title={
                      templatesLocked
                        ? '盲标模式下不可修改共享模板，请先退出盲标'
                        : '新建模板（当前椎体）'
                    }
                    aria-label="新建模板"
                    onClick={onNewTemplate}
                  >
                    <Icon name="polygon" size={14} />
                  </button>
                  <button
                    type="button"
                    className="btn-icon-plain"
                    disabled={!activeTemplate || locked || Boolean(candidate) || templatesLocked}
                    title={
                      templatesLocked
                        ? '盲标模式下不可修改共享模板，请先退出盲标'
                        : '编辑当前模板轮廓与上终板（来源帧不同会自动跳转并提示）'
                    }
                    aria-label="编辑当前模板"
                    onClick={onEditTemplate}
                  >
                    <Icon name="edit" size={14} />
                  </button>
                  <button
                    type="button"
                    className="btn-icon-plain btn-icon-danger"
                    disabled={!activeTemplate || locked || Boolean(candidate) || templatesLocked}
                    title={
                      templatesLocked
                        ? '盲标模式下不可修改共享模板，请先退出盲标'
                        : '删除当前模板'
                    }
                    aria-label="删除当前模板"
                    onClick={onDeleteTemplate}
                  >
                    <Icon name="trash" size={14} />
                  </button>
                  <button
                    type="button"
                    className="btn btn-xs btn-accent-soft template-place-btn"
                    disabled={!canPlaceTemplate || locked}
                    title={
                      canPlaceTemplate
                        ? '在当前椎体放置模板（T）'
                        : activeTemplate
                          ? '请先确认或取消当前操作'
                          : '当前椎体还没有模板'
                    }
                    onClick={onPlaceTemplate}
                  >
                    <Icon name="template" size={14} />
                    <span>放置</span>
                  </button>
                </>
              )}
            </div>
          </div>

          {templateDraft ? (
            <>
              <div className="variant-row draft-source-row">
                <span className="field-label">来源帧</span>
                <span className="draft-source" title={templateDraft.sourceImage}>
                  {templateDraft.sourceImage}
                </span>
              </div>
              <TemplatePreview
                template={
                  templateDraftGeometry && templateDraft.contour.length >= 3
                    ? {
                        vertebra: templateDraft.vertebra,
                        version: 0,
                        source_image: templateDraft.editingSource ?? templateDraft.sourceImage,
                        angle_deg: templateDraftGeometry.angle_deg ?? 0,
                        sign: templateDraftGeometry.sign,
                        area_px2: templateDraftGeometry.area_px2,
                        linear_size_px: Math.sqrt(Math.max(templateDraftGeometry.area_px2, 0)),
                        centroid: templateDraftGeometry.centroid ?? [0, 0],
                        contour: templateDraft.contour,
                        endplate: templateDraftGeometry.arc
                          ? {
                              angle_deg: templateDraftGeometry.arc.angle_deg,
                              sign: templateDraftGeometry.sign,
                              arc_points: templateDraftGeometry.arc.points,
                            }
                          : undefined,
                      }
                    : null
                }
                draft
              />
              <div className="template-metrics">
                <div className="metric-box">
                  <span className="metric-label">顶点</span>
                  <span className="metric-value">{templateDraft.contour.length}</span>
                </div>
                <div className="metric-box">
                  <span className="metric-label">角度</span>
                  <span className="metric-value">
                    {templateDraftGeometry?.angle_deg != null
                      ? `${fmtSigned(templateDraftGeometry.angle_deg, 1)}°`
                      : '—'}
                  </span>
                </div>
                <div className="metric-box">
                  <span className="metric-label">面积</span>
                  <span className="metric-value">
                    {templateDraft.contour.length >= 3
                      ? formatArea(templateDraftGeometry?.area_px2 ?? 0)
                      : '—'}
                  </span>
                </div>
                <div className="metric-box" title="方向符号（F 翻转）">
                  <span className="metric-label">方向</span>
                  <span className="metric-value">
                    {templateDraft.sign < 0 ? '翻转' : '正向'}
                  </span>
                </div>
              </div>
              <div className="draft-actions-row">
                <button
                  type="button"
                  className="btn btn-primary btn-sm draft-save-btn"
                  disabled={!canSaveTemplate || locked}
                  title="保存模板（Enter）"
                  onClick={onSaveTemplate}
                >
                  <Icon name="check" size={14} />
                  保存模板
                </button>
                <button
                  type="button"
                  className="btn btn-sm"
                  disabled={
                    locked ||
                    templateDraft.arcStart === null ||
                    templateDraft.arcEnd === null
                  }
                  title={`切换上终板短弧/长弧（当前：${templateDraft.arcLong ? '长弧' : '短弧'}，Tab / X）`}
                  onClick={onToggleDraftArc}
                >
                  <Icon name="branch" size={14} />
                  {templateDraft.arcLong ? '长弧' : '短弧'}
                </button>
                <button
                  type="button"
                  className="btn btn-sm"
                  disabled={locked || !templateDraft.closed}
                  title="返回重新选择上终板端点"
                  onClick={onRewindDraft}
                >
                  <Icon name="rotate" size={14} />
                  重选
                </button>
                <button
                  type="button"
                  className="btn btn-sm"
                  disabled={locked}
                  title="取消模板编辑（Esc）"
                  onClick={onCancelDraft}
                >
                  <Icon name="x" size={14} />
                  取消
                </button>
              </div>
            </>
          ) : (
            <>
              {variants.length > 1 ? (
                <div className="variant-row">
                  <span className="field-label">模板版本</span>
                  <Dropdown
                    value={activeKey}
                    options={variants.map((variant) => ({
                      value: variantKey(variant),
                      label: `${variantLabel(variant)}${variant.active ? ' · 当前' : ''}`,
                    }))}
                    onChange={(key) => {
                      const next = variants.find((variant) => variantKey(variant) === key);
                      if (next) onSelectVariant(next);
                    }}
                    ariaLabel="选择当前模板"
                    disabled={Boolean(candidate) || locked}
                    className="variant-dropdown"
                  />
                </div>
              ) : null}
              <TemplatePreview template={activeTemplate} />
              <div className="template-metrics">
                <div className="metric-box">
                  <span className="metric-label">版本</span>
                  <span className="metric-value">
                    {activeTemplate ? `v${activeTemplate.version}` : '—'}
                  </span>
                </div>
                <div className="metric-box">
                  <span className="metric-label">角度</span>
                  <span className="metric-value">
                    {activeTemplate ? `${fmtSigned(activeTemplate.angle_deg, 1)}°` : '—'}
                  </span>
                </div>
                <div className="metric-box">
                  <span className="metric-label">面积</span>
                  <span className="metric-value">
                    {activeTemplate ? formatArea(activeTemplate.area_px2) : '—'}
                  </span>
                </div>
                <div className="metric-box" title="线性尺寸">
                  <span className="metric-label">尺寸</span>
                  <span className="metric-value">
                    {activeTemplate ? `${activeTemplate.linear_size_px.toFixed(1)} px` : '—'}
                  </span>
                </div>
              </div>
            </>
          )}
        </section>
        <section className="card readout-card" aria-label="读数">
          <div className="card-head">
            <h3 className="card-title">读数</h3>
            <div className="card-head-right">
              {repeatId ? (
                <span className="chip chip-repeat">盲标 {repeatId}</span>
              ) : null}
              {candidate ? (
                <span className="chip chip-accent">{candidate.stage === 'place' ? '放置中' : '调整中'}</span>
              ) : selectedMeasurement ? (
                <span
                  className={`chip ${
                    selectedMeasurement.review_state === 'draft' ? 'chip-yellow' : 'chip-green'
                  }`}
                >
                  {selected} · {measurementStateLabel(selectedMeasurement)}
                </span>
              ) : selectedMissing ? (
                <span className="chip chip-muted">
                  {selected} · 缺失 · {missingStateLabel(selectedMissing)}
                </span>
              ) : null}
            </div>
          </div>
          <div className="readout-main">
            <span className={`lambda-value ${readout ? '' : 'is-empty'}`} title="λ = 目标线性尺寸 / 模板线性尺寸">
              {readout ? `×${readout.lam.toFixed(3)}` : '—'}
            </span>
            <span className="lambda-percent">
              {readout ? `${(readout.lam * 100).toFixed(1)}%` : ''}
            </span>
          </div>
          <div className="readout-grid">
            <div className="readout-cell">
              <span className="metric-label">角度 θ</span>
              <span className="metric-value">
                {readout
                  ? readout.directionMissing
                    ? '方向缺失'
                    : `${fmtSigned(readout.angle, 1)}°`
                  : '—'}
              </span>
            </div>
            <div className="readout-cell">
              <span className="metric-label">面积</span>
              <span className="metric-value">{readout ? formatArea(readout.area) : '—'}</span>
            </div>
            {selectedMeasurement && !candidate ? (
              <div className="readout-cell">
                <span className="metric-label">边缘贴合</span>
                <span className="metric-value">
                  {selectedMeasurement.edge_score != null
                    ? selectedMeasurement.edge_score.toFixed(2)
                    : '—'}
                </span>
              </div>
            ) : null}
          </div>
          {!readout ? (
            <div
              className="readout-empty"
              title="点击画布轮廓或下方表格行查看读数"
            >
              未选择标注
            </div>
          ) : null}
          {guidance && candidate ? (
            <div className="guidance-row" role="status" aria-live="polite">
              <span className="guidance-title">贴合建议</span>
              <span className="guidance-detail">
                dx {guidance.dx > 0 ? '+' : ''}
                {guidance.dx} · dy {guidance.dy > 0 ? '+' : ''}
                {guidance.dy} · 提升 {guidance.gain.toFixed(3)}
              </span>
              <button
                type="button"
                className="btn btn-xs btn-accent-soft"
                disabled={locked}
                title="应用贴合建议（A），不会自动保存"
                onClick={onApplyGuidance}
              >
                应用
              </button>
              <button
                type="button"
                className="btn-icon-plain"
                aria-label="忽略贴合建议"
                title="忽略贴合建议"
                onClick={onDismissGuidance}
              >
                <Icon name="x" size={12} />
              </button>
            </div>
          ) : null}
        </section>

        <section className="card measurements-card" aria-label="当前帧标注">
          <div className="card-head">
            <h3 className="card-title">当前帧标注</h3>
            <div className="card-head-right">
              {canConfirmFrame ? (
                <button
                  type="button"
                  className="btn btn-xs"
                  disabled={locked}
                  title="确认本帧所有草稿（未记录的椎体保持未记录）"
                  onClick={onConfirmFrame}
                >
                  整帧确认 ({frameStats.drafts})
                </button>
              ) : null}
              <span className="chip chip-muted" title={`本帧已记录 ${frameStats.recorded}/6 椎体`}>
                {frameStats.recorded}/{VERTEBRAE.length}
              </span>
            </div>
          </div>

          <div className="measure-table-wrap">
            <table className="measure-table">
              <thead>
                <tr>
                  <th scope="col">椎体</th>
                  <th scope="col">角度</th>
                  <th scope="col">λ</th>
                  <th scope="col">模板</th>
                  <th scope="col">状态</th>
                </tr>
              </thead>
              <tbody>
                {recordedRows.length === 0 ? (
                  <tr className="empty-row">
                    <td colSpan={5}>暂无标注</td>
                  </tr>
                ) : (
                  recordedRows.map((level) => {
                    const measurement = vertebrae[level];
                    const record = missing[level];
                    const isSelected = selected === level;
                    if (measurement) {
                      const isDraft = measurement.review_state === 'draft';
                      const directionMissing =
                        measurement.direction_status != null &&
                        measurement.direction_status !== 'measured';
                      const levelVariants = context?.templates?.[level] ?? [];
                      const levelTemplate = resolveTemplateVariant(
                        levelVariants,
                        templateChoices[level] ?? null,
                      );
                      const mismatch = isTemplateMismatch(measurement, levelTemplate);
                      const lam = measurement.transform?.lam ?? 1;
                      const ai = Boolean(measurement.source?.toLowerCase().startsWith('llm'));
                      const activeName = levelTemplate
                        ? `v${levelTemplate.version} · ${basename(levelTemplate.source_image)}`
                        : '无当前模板';
                      return (
                        <tr
                          key={level}
                          className={`${isSelected ? 'is-selected' : ''} ${
                            isDraft ? 'is-draft' : ''
                          } ${mismatch ? 'is-mismatch' : ''}`}
                          onClick={() => onSelectMeasurement(level)}
                        >
                          <td>
                            <button
                              type="button"
                              className="row-select"
                              aria-label={`选择 ${level} 测量`}
                              aria-pressed={isSelected}
                              onClick={(event) => {
                                event.stopPropagation();
                                onSelectMeasurement(level);
                              }}
                            >
                              <span
                                className="row-dot"
                                style={{
                                  backgroundColor: isDraft ? '#ffd60a' : '#30d158',
                                }}
                                aria-hidden="true"
                              />
                              {level}
                              {ai ? <span className="ai-tag">AI</span> : null}
                            </button>
                          </td>
                          <td className={directionMissing ? 'muted-cell' : 'num-cell'}>
                            {directionMissing
                              ? '方向缺失'
                              : `${fmtSigned(measurement.angle_deg, 1)}°`}
                          </td>
                          <td className="num-cell">×{lam.toFixed(3)}</td>
                          <td
                            className={mismatch ? 'mismatch-cell' : 'num-cell'}
                            title={
                              mismatch
                                ? `测量模板 v${measurement.template_version ?? 1} · ${basename(
                                    measurement.template_source,
                                  )}\n当前模板 ${activeName}`
                                : `v${measurement.template_version ?? 1} · ${basename(
                                    measurement.template_source,
                                  )}`
                            }
                          >
                            v{measurement.template_version ?? 1}
                            {mismatch ? '≠' : ''}
                          </td>
                          <td>
                            <span
                              className={`state-text ${isDraft ? 'is-draft' : 'is-confirmed'}`}
                            >
                              {measurementStateLabel(measurement)}
                            </span>
                          </td>
                        </tr>
                      );
                    }
                    if (record) {
                      return (
                        <tr
                          key={level}
                          className={`is-missing ${isSelected ? 'is-selected' : ''}`}
                          onClick={() => onSelectMeasurement(level)}
                        >
                          <td>
                            <button
                              type="button"
                              className="row-select"
                              aria-label={`选择 ${level} 缺失记录`}
                              aria-pressed={isSelected}
                              onClick={(event) => {
                                event.stopPropagation();
                                onSelectMeasurement(level);
                              }}
                            >
                              <span
                                className="row-dot"
                                style={{ backgroundColor: '#8e8e93' }}
                                aria-hidden="true"
                              />
                              {level}
                            </button>
                          </td>
                          <td className="muted-cell" colSpan={2} title={record.note || ''}>
                            {formatMissingReason(record.reason)}
                          </td>
                          <td className="num-cell">—</td>
                          <td>
                            <span className="state-text is-missing">
                              {missingStateLabel(record)}
                            </span>
                          </td>
                        </tr>
                      );
                    }
                    return null;
                  })
                )}
              </tbody>
            </table>
          </div>

          {selectedMeasurement || selectedMissing ? (
            <div className="selected-details">
              {selectedMeasurement ? (
                <>
                  <div className="detail-line">
                    <strong>{selected}</strong> · {measurementStateLabel(selectedMeasurement)} ·
                    测量模板 v{selectedMeasurement.template_version ?? 1} ·{' '}
                    {basename(selectedMeasurement.template_source)}
                  </div>
                  <div className="detail-line detail-muted">
                    质心 ({selectedMeasurement.centroid[0].toFixed(1)},{' '}
                    {selectedMeasurement.centroid[1].toFixed(1)}) · φ{' '}
                    {selectedMeasurement.transform
                      ? `${fmtSigned(selectedMeasurement.transform.phi_deg, 1)}°`
                      : '—'}{' '}
                    · 贴合{' '}
                    {selectedMeasurement.edge_score != null
                      ? selectedMeasurement.edge_score.toFixed(2)
                      : '—'}
                  </div>
                  {selectedMismatch && selectedTemplate ? (
                    <div className="detail-warning">
                      <Icon name="alert" size={13} />
                      <span>
                        测量模板 v{selectedMeasurement.template_version ?? 1}（
                        {basename(selectedMeasurement.template_source)}）与当前模板 v
                        {selectedTemplate.version}（{basename(selectedTemplate.source_image)}）不一致
                      </span>
                    </div>
                  ) : null}
                </>
              ) : selectedMissing ? (
                <>
                  <div className="detail-line">
                    <strong>{selected}</strong> · 缺失记录 ·{' '}
                    {formatMissingReason(selectedMissing.reason)} ·{' '}
                    {missingStateLabel(selectedMissing)}
                  </div>
                  {selectedMissing.note ? (
                    <div className="detail-line detail-muted">备注：{selectedMissing.note}</div>
                  ) : null}
                </>
              ) : null}
            </div>
          ) : null}

          <div className="frame-summary-row">
            <div
              className={`frame-summary ${
                frameStats.unrecorded.length === 0 ? 'is-complete' : 'is-incomplete'
              }`}
              aria-live="polite"
              title={
                frameStats.unrecorded.length === 0
                  ? '本帧 6/6 椎体已记录'
                  : `未记录：${frameStats.unrecorded.join('、')}`
              }
            >
              {frameStats.unrecorded.length === 0
                ? '已记录 6/6'
                : `未记录 ${frameStats.unrecorded.join('、')}`}
              {context?.frame_status ? ` · ${FRAME_STATUS_LABELS[context.frame_status]}` : ''}
            </div>
            <div className="frame-quick-actions">
              <button
                type="button"
                className="link-btn"
                disabled={!canCarry}
                title={`沿用上一帧的标注作为当前帧草稿${repeatScopeSuffix(repeatId)}`}
                onClick={onCarryPrevious}
              >
                沿用
              </button>
              <button
                type="button"
                className="link-btn"
                disabled={!canBatch}
                title={`将当前椎体模板批量应用到后续帧（草稿）${repeatScopeSuffix(repeatId)}`}
                onClick={onBatchApply}
              >
                批量
              </button>
            </div>
          </div>
        </section>

      </div>

      <div className="inspector-actions" role="group" aria-label="标注操作">
        <div className="actions-row">
          <button
            type="button"
            className="btn action-btn"
            disabled={!canSaveDraft || locked}
            title={saveDraftTitle}
            onClick={onSaveDraft}
          >
            <Icon name="save" size={15} />
            <span>保存草稿</span>
          </button>
          <button
            type="button"
            className="btn btn-primary action-btn"
            disabled={!canConfirm || locked}
            title="保存为已确认（Enter）"
            onClick={onConfirm}
          >
            <Icon name="check" size={15} />
            <span>确认</span>
          </button>
        </div>
        <div className="actions-row">
          <button
            type="button"
            className="btn action-btn"
            disabled={!canEdit || locked}
            title="编辑选中标注（E）"
            onClick={onEditSelected}
          >
            <Icon name="edit" size={15} />
            <span>编辑</span>
          </button>
          <button
            type="button"
            className="btn action-btn"
            disabled={!canFlip || locked}
            title="翻转方向（F）"
            onClick={onFlip}
          >
            <Icon name="flip" size={15} />
            <span>翻转</span>
          </button>
          <button
            type="button"
            className="btn action-btn"
            disabled={!canMissing || locked}
            title="标记/修改缺失（M）"
            onClick={onMissing}
          >
            <Icon name="target" size={15} />
            <span>缺失</span>
          </button>
          <button
            type="button"
            className="btn btn-danger action-btn"
            disabled={!canDelete || locked}
            title="删除选中标注或缺失（Delete）"
            onClick={onDelete}
          >
            <Icon name="trash" size={15} />
            <span>删除</span>
          </button>
        </div>
      </div>
    </aside>
  );
}
