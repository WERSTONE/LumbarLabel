import { useEffect, useId, useState, type FormEvent } from 'react';
import {
  fetchSubjectTemplates,
  importTemplates,
  safeErrorMessage,
} from '../api/client';
import type { TemplateImportResponse, TemplateVariant } from '../api/types';
import {
  summarizeTemplateVariants,
  templateLevels,
} from '../lib/templateImport';
import { Dropdown } from './Dropdown';
import { Icon } from './Icons';
import { Modal } from './Modal';
import { TemplateLibraryPanel } from './TemplateLibraryPanel';

interface TemplateImportDialogProps {
  subject: string;
  subjects: string[];
  existingTemplates?: Record<string, TemplateVariant[]> | null;
  initialMode?: 'subjects' | 'library';
  onClose: () => void;
  onImported: (result: TemplateImportResponse) => void;
}

interface TemplatesState {
  status: 'idle' | 'loading' | 'ready' | 'error';
  templates?: Record<string, TemplateVariant[]>;
  error?: string;
}

export function TemplateImportDialog({
  subject,
  subjects,
  existingTemplates,
  initialMode = 'subjects',
  onClose,
  onImported,
}: TemplateImportDialogProps) {
  const sources = subjects.filter((name) => name && name !== subject);
  const [source, setSource] = useState('');
  const [templatesState, setTemplatesState] = useState<TemplatesState>({ status: 'idle' });
  const [loadNonce, setLoadNonce] = useState(0);
  const [selected, setSelected] = useState<string[]>([]);
  const [overwrite, setOverwrite] = useState(false);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [mode, setMode] = useState<'subjects' | 'library'>(initialMode);
  const [libraryBusy, setLibraryBusy] = useState(false);
  const overwriteId = useId();

  useEffect(() => {
    setSelected([]);
    setError(null);
    if (!source) {
      setTemplatesState({ status: 'idle' });
      return;
    }
    let cancelled = false;
    setTemplatesState({ status: 'loading' });
    void fetchSubjectTemplates(source)
      .then((response) => {
        if (cancelled) return;
        const templates = response?.templates ?? {};
        const levels = templateLevels(templates);
        setTemplatesState({ status: 'ready', templates });
        setSelected(levels);
      })
      .catch((loadError: unknown) => {
        if (cancelled) return;
        setTemplatesState({ status: 'error', error: safeErrorMessage(loadError) });
      });
    return () => {
      cancelled = true;
    };
  }, [source, loadNonce]);

  const levels =
    templatesState.status === 'ready' ? templateLevels(templatesState.templates) : [];
  const loading = templatesState.status === 'loading';
  const hasTargetTemplate = (level: string) =>
    Boolean(existingTemplates?.[level] && existingTemplates[level]!.length > 0);
  const selectedTargetExisting = levels
    .filter((level) => selected.includes(level))
    .filter(hasTargetTemplate).length;
  const overwriteSummary = overwrite
    ? `将覆盖 ${selectedTargetExisting} 个 / 跳过 0 个同名来源模板`
    : `将覆盖 0 个 / 跳过 ${selectedTargetExisting} 个同名来源模板`;

  const toggleLevel = (level: string) => {
    if (busy) return;
    setSelected((previous) =>
      previous.includes(level)
        ? previous.filter((item) => item !== level)
        : [...previous, level],
    );
  };

  const submitDisabled =
    busy ||
    !source ||
    loading ||
    templatesState.status !== 'ready' ||
    levels.length === 0 ||
    selected.length === 0;

  const handleSubmit = async (event: FormEvent) => {
    event.preventDefault();
    if (submitDisabled) return;
    setBusy(true);
    setError(null);
    try {
      const response = await importTemplates({
        subject,
        source_subject: source,
        vertebrae: levels.filter((level) => selected.includes(level)),
        overwrite_existing: overwrite,
      });
      setBusy(false);
      onImported(response);
      onClose();
    } catch (submitError) {
      setError(`导入失败：${safeErrorMessage(submitError)}`);
      setBusy(false);
    }
  };

  return (
    <Modal
      title={`导入模板 · ${subject}`}
      onClose={onClose}
      width={500}
      closeDisabled={busy || libraryBusy}
    >
      <div className="template-mode-switch" role="group" aria-label="模板来源">
        <button
          type="button"
          className={`template-mode-btn ${mode === 'subjects' ? 'is-active' : ''}`}
          aria-pressed={mode === 'subjects'}
          disabled={busy || libraryBusy}
          onClick={() => setMode('subjects')}
        >
          其他对象
        </button>
        <button
          type="button"
          className={`template-mode-btn ${mode === 'library' ? 'is-active' : ''}`}
          aria-pressed={mode === 'library'}
          disabled={busy || libraryBusy}
          onClick={() => setMode('library')}
        >
          共享模板库
        </button>
      </div>
      {mode === 'library' ? (
        <TemplateLibraryPanel
          subject={subject}
          existingTemplates={existingTemplates}
          onClose={onClose}
          onImported={onImported}
          onBusyChange={setLibraryBusy}
        />
      ) : sources.length === 0 ? (
        <>
          <div className="dialog-empty template-import-empty">
            <Icon name="template" size={22} />
            <span>没有其他对象可导入</span>
            <span className="dialog-hint">请先在数据目录中添加其他包含模板的对象。</span>
          </div>
          <div className="modal-actions">
            <span className="modal-actions-spacer" />
            <button type="button" className="btn btn-primary" data-autofocus onClick={onClose}>
              关闭
            </button>
          </div>
        </>
      ) : (
        <form className="dialog-form template-import-form" onSubmit={handleSubmit}>
          <p className="dialog-hint">
            复制来源模板到 {subject}；不修改来源对象或已保存的测量标注。
          </p>
          <div className="field">
            <label className="field-label" htmlFor="template-import-source">
              来源对象
            </label>
            <Dropdown
              id="template-import-source"
              value={source}
              options={sources.map((name) => ({ value: name, label: name }))}
              onChange={(value) => {
                if (busy) return;
                setSource(value);
                setError(null);
                setOverwrite(false);
              }}
              ariaLabel="选择来源对象"
              placeholder="选择来源对象"
              className="field-dropdown"
              disabled={busy}
              dataAutofocus
            />
          </div>

          {!source ? (
            <div className="dialog-empty template-import-empty">
              选择来源对象查看模板。
            </div>
          ) : loading ? (
            <div className="dialog-loading" role="status">
              <span className="spinner spinner-sm" /> 正在读取来源模板…
            </div>
          ) : templatesState.status === 'error' ? (
            <div className="dialog-error template-import-error" role="alert">
              <span>读取来源模板失败：{templatesState.error}</span>
              <button
                type="button"
                className="btn btn-xs"
                disabled={busy}
                onClick={() => setLoadNonce((value) => value + 1)}
              >
                <Icon name="refresh" size={12} /> 重试
              </button>
            </div>
          ) : templatesState.status === 'ready' && levels.length === 0 ? (
            <div className="dialog-empty template-import-empty">
              来源对象没有可导入的模板。
            </div>
          ) : templatesState.status === 'ready' ? (
            <>
              <div className="field-label">
                选择椎体（{selected.length}/{levels.length}）
              </div>
              <div
                className="import-vertebra-list"
                role="group"
                aria-label="选择要导入的椎体"
              >
                {levels.map((level) => {
                  const variants = templatesState.templates?.[level] ?? [];
                  const checked = selected.includes(level);
                  const targetHas = hasTargetTemplate(level);
                  return (
                    <label
                      key={level}
                      className={`import-vertebra-row ${checked ? 'is-checked' : ''}`}
                    >
                      <input
                        type="checkbox"
                        checked={checked}
                        disabled={busy}
                        aria-label={`导入 ${level} 模板`}
                        onChange={() => toggleLevel(level)}
                      />
                      <span className="import-vertebra-level">{level}</span>
                      <span className="import-vertebra-meta">
                        <span>{summarizeTemplateVariants(variants)}</span>
                        {targetHas ? (
                          <span className="chip chip-yellow import-target-note">
                            {overwrite
                              ? '将覆盖同名来源模板'
                              : '目标已有模板，默认跳过同名来源'}
                          </span>
                        ) : (
                          <span className="chip chip-muted import-target-note">
                            目标无模板
                          </span>
                        )}
                      </span>
                    </label>
                  );
                })}
              </div>
              {selected.length === 0 ? (
                <div className="dialog-hint import-selection-hint" role="status">
                  请至少选择一个椎体。
                </div>
              ) : null}
            </>
          ) : null}

          <label className="import-overwrite-row" htmlFor={overwriteId}>
            <input
              id={overwriteId}
              type="checkbox"
              checked={overwrite}
              disabled={busy}
              onChange={(event) => setOverwrite(event.target.checked)}
            />
            <span>
              <span className="import-overwrite-title">覆盖目标中同来源模板</span>
              <span className="dialog-hint">关闭时跳过同名模板，开启后覆盖。</span>
            </span>
          </label>

          {error ? (
            <div className="dialog-error" role="alert">
              {error}
            </div>
          ) : null}

          <div className="modal-actions">
            {templatesState.status === 'ready' && levels.length > 0 ? (
              <span
                className={`import-overwrite-summary ${
                  overwrite ? 'is-overwrite' : ''
                }`}
                role="status"
              >
                {overwriteSummary}
              </span>
            ) : null}
            <span className="modal-actions-spacer" />
            <button type="button" className="btn" disabled={busy} onClick={onClose}>
              取消
            </button>
            <button
              type="submit"
              className="btn btn-primary"
              aria-busy={busy}
              disabled={submitDisabled}
            >
              {busy ? <span className="spinner spinner-sm" /> : null}
              {busy ? '导入中…' : '导入模板'}
            </button>
          </div>
        </form>
      )}
    </Modal>
  );
}
