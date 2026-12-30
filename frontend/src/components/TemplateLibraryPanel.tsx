import {
  useCallback,
  useEffect,
  useId,
  useMemo,
  useRef,
  useState,
} from 'react';
import {
  deleteTemplateLibraryEntry,
  fetchTemplateLibrary,
  importTemplateLibrary,
  safeErrorMessage,
  saveTemplateLibrary,
} from '../api/client';
import type {
  TemplateLibraryEntry,
  TemplateLibraryImportResponse,
  TemplateVariant,
} from '../api/types';
import {
  summarizeTemplateVariants,
  templateLevels,
} from '../lib/templateImport';
import {
  formatTemplateLibraryTime,
  libraryEntryLevels,
} from '../lib/templateLibrary';
import { ConfirmDialog } from './ConfirmDialog';
import { Icon } from './Icons';

interface TemplateLibraryPanelProps {
  subject: string;
  existingTemplates?: Record<string, TemplateVariant[]> | null;
  onClose: () => void;
  onImported: (result: TemplateLibraryImportResponse) => void;
  onBusyChange?: (busy: boolean) => void;
}

interface EntriesState {
  status: 'loading' | 'ready' | 'error';
  entries: TemplateLibraryEntry[];
  error?: string;
}

type BusyAction = 'save' | 'delete' | 'import' | null;

export function TemplateLibraryPanel({
  subject,
  existingTemplates,
  onClose,
  onImported,
  onBusyChange,
}: TemplateLibraryPanelProps) {
  const [entriesState, setEntriesState] = useState<EntriesState>({
    status: 'loading',
    entries: [],
  });
  const [busyAction, setBusyAction] = useState<BusyAction>(null);
  const [saveOpen, setSaveOpen] = useState(false);
  const [saveName, setSaveName] = useState(`${subject} 模板`);
  const [saveLevels, setSaveLevels] = useState<string[] | null>(null);
  const [saveOverwrite, setSaveOverwrite] = useState(false);
  const [saveMessage, setSaveMessage] = useState<{
    tone: 'success' | 'error';
    text: string;
  } | null>(null);
  const [selectedEntryId, setSelectedEntryId] = useState<string | null>(null);
  const [importLevels, setImportLevels] = useState<string[]>([]);
  const [importOverwrite, setImportOverwrite] = useState(false);
  const [importError, setImportError] = useState<string | null>(null);
  const [deleteTarget, setDeleteTarget] = useState<TemplateLibraryEntry | null>(
    null,
  );
  const [actionMessage, setActionMessage] = useState<string | null>(null);
  const [actionError, setActionError] = useState<string | null>(null);
  const requestIdRef = useRef(0);
  const importDockRef = useRef<HTMLDivElement>(null);
  const saveNameId = useId();
  const saveOverwriteId = useId();
  const importOverwriteId = useId();

  const busy = busyAction !== null;

  useEffect(() => {
    onBusyChange?.(busy);
  }, [busy, onBusyChange]);

  const loadEntries = useCallback(async () => {
    const requestId = requestIdRef.current + 1;
    requestIdRef.current = requestId;
    setEntriesState((previous) => ({
      status: 'loading',
      entries: previous.entries,
    }));
    try {
      const response = await fetchTemplateLibrary();
      if (requestId !== requestIdRef.current) return;
      setEntriesState({
        status: 'ready',
        entries: Array.isArray(response?.entries) ? response.entries : [],
      });
    } catch (err) {
      if (requestId !== requestIdRef.current) return;
      setEntriesState({
        status: 'error',
        entries: [],
        error: safeErrorMessage(err),
      });
    }
  }, []);

  useEffect(() => {
    void loadEntries();
  }, [loadEntries]);

  const entries = entriesState.entries;

  useEffect(() => {
    if (entriesState.status !== 'ready') return;
    if (!selectedEntryId) return;
    if (entries.some((entry) => entry.id === selectedEntryId)) return;
    setSelectedEntryId(null);
    setImportLevels([]);
    setImportOverwrite(false);
    setImportError(null);
  }, [entries, entriesState.status, selectedEntryId]);

  useEffect(() => {
    if (!selectedEntryId) return;
    const frame = window.requestAnimationFrame(() => {
      importDockRef.current?.scrollIntoView?.({ block: 'nearest' });
    });
    return () => window.cancelAnimationFrame(frame);
  }, [selectedEntryId]);

  const currentLevels = useMemo(
    () => templateLevels(existingTemplates ?? undefined),
    [existingTemplates],
  );
  const selectedSaveLevels =
    saveLevels === null
      ? currentLevels
      : saveLevels.filter((level) => currentLevels.includes(level));

  const toggleSaveLevel = (level: string) => {
    if (busy) return;
    const base = selectedSaveLevels;
    setSaveLevels(
      base.includes(level)
        ? base.filter((item) => item !== level)
        : [...base, level],
    );
  };

  const handleSave = async () => {
    if (busy) return;
    const name = saveName.trim();
    if (!name) {
      setSaveMessage({ tone: 'error', text: '请输入模板组名称。' });
      return;
    }
    if (name.length > 80) {
      setSaveMessage({ tone: 'error', text: '模板组名称不能超过 80 个字符。' });
      return;
    }
    const vertebrae = currentLevels.filter((level) =>
      selectedSaveLevels.includes(level),
    );
    if (vertebrae.length === 0) {
      setSaveMessage({ tone: 'error', text: '请选择至少一个要保存的椎体模板。' });
      return;
    }
    setBusyAction('save');
    setSaveMessage(null);
    try {
      const response = await saveTemplateLibrary({
        subject,
        name,
        vertebrae,
        overwrite: saveOverwrite,
      });
      setSaveMessage({
        tone: 'success',
        text: `已保存模板组“${response.entry?.name ?? name}”到共享库。`,
      });
      setSaveOverwrite(false);
      await loadEntries();
    } catch (err) {
      setSaveMessage({
        tone: 'error',
        text: `保存失败：${safeErrorMessage(err)}`,
      });
    } finally {
      setBusyAction(null);
    }
  };

  const selectedEntry =
    entries.find((entry) => entry.id === selectedEntryId) ?? null;
  const selectedEntryLevels = selectedEntry
    ? libraryEntryLevels(selectedEntry)
    : [];
  const selectedImportLevels = importLevels.filter((level) =>
    selectedEntryLevels.includes(level),
  );

  const selectEntry = (entry: TemplateLibraryEntry) => {
    if (busy) return;
    setSelectedEntryId(entry.id);
    setImportLevels(libraryEntryLevels(entry));
    setImportOverwrite(false);
    setImportError(null);
    setActionMessage(null);
    setActionError(null);
  };

  const toggleImportLevel = (level: string) => {
    if (busy) return;
    const base = selectedImportLevels;
    setImportLevels(
      base.includes(level)
        ? base.filter((item) => item !== level)
        : [...base, level],
    );
  };

  const handleImport = async () => {
    if (busy || !selectedEntry) return;
    const vertebrae = selectedEntryLevels.filter((level) =>
      selectedImportLevels.includes(level),
    );
    if (vertebrae.length === 0) return;
    setBusyAction('import');
    setImportError(null);
    try {
      const response = await importTemplateLibrary({
        subject,
        entry_id: selectedEntry.id,
        vertebrae,
        overwrite_existing: importOverwrite,
      });
      setBusyAction(null);
      onImported(response);
      onClose();
    } catch (err) {
      setImportError(`导入失败：${safeErrorMessage(err)}`);
      setBusyAction(null);
    }
  };

  const handleDeleteConfirm = async () => {
    const target = deleteTarget;
    setDeleteTarget(null);
    if (!target || busy) return;
    setBusyAction('delete');
    setActionError(null);
    setActionMessage(null);
    try {
      const response = await deleteTemplateLibraryEntry(target.id);
      if (selectedEntryId === target.id) {
        setSelectedEntryId(null);
        setImportLevels([]);
        setImportOverwrite(false);
        setImportError(null);
      }
      if (Array.isArray(response?.entries)) {
        setEntriesState({ status: 'ready', entries: response.entries });
      } else {
        await loadEntries();
      }
      setActionMessage(`已删除模板组“${target.name}”。`);
    } catch (err) {
      setActionError(`删除失败：${safeErrorMessage(err)}`);
    } finally {
      setBusyAction(null);
    }
  };

  const hasTargetTemplate = (level: string) =>
    Boolean(existingTemplates?.[level] && existingTemplates[level]!.length > 0);
  const selectedImportTargetExisting = selectedImportLevels.filter(
    hasTargetTemplate,
  ).length;
  const importOverwriteSummary = importOverwrite
    ? `将覆盖 ${selectedImportTargetExisting} 个 / 跳过 0 个同名来源模板`
    : `将覆盖 0 个 / 跳过 ${selectedImportTargetExisting} 个同名来源模板`;

  const saveDisabled =
    busy ||
    currentLevels.length === 0 ||
    selectedSaveLevels.length === 0 ||
    saveName.trim() === '';

  return (
    <div className="template-library-panel">
      <p className="dialog-hint">
        共享模板库保存跨对象的模板组；导入不会修改来源对象，也不会覆盖当前帧已保存的测量标注。
      </p>

      <div className="template-library-save">
        <button
          type="button"
          className="template-library-save-toggle"
          aria-expanded={saveOpen}
          disabled={busy}
          onClick={() => setSaveOpen((value) => !value)}
        >
          <Icon name="plus" size={13} />
          <span>保存当前对象模板到库</span>
          <Icon
            name="chevronDown"
            size={13}
            className={`template-library-save-chevron ${
              saveOpen ? 'is-open' : ''
            }`}
          />
        </button>
        {saveOpen ? (
          <div className="template-library-save-body">
            <div className="field">
              <label className="field-label" htmlFor={saveNameId}>
                模板组名称
              </label>
              <input
                id={saveNameId}
                className="text-input"
                type="text"
                value={saveName}
                maxLength={80}
                disabled={busy}
                placeholder={`${subject} 模板`}
                aria-label="模板组名称"
                onChange={(event) => setSaveName(event.target.value)}
              />
            </div>
            {currentLevels.length === 0 ? (
              <div className="dialog-hint">
                当前对象没有可保存的模板；请先为当前对象创建模板。
              </div>
            ) : (
              <>
                <div className="field-label">
                  要保存的椎体（已选择 {selectedSaveLevels.length}/
                  {currentLevels.length}）
                </div>
                <div
                  className="import-vertebra-list"
                  role="group"
                  aria-label="选择要保存到模板库的椎体"
                >
                  {currentLevels.map((level) => {
                    const variants = existingTemplates?.[level] ?? [];
                    const checked = selectedSaveLevels.includes(level);
                    return (
                      <label
                        key={level}
                        className={`import-vertebra-row ${
                          checked ? 'is-checked' : ''
                        }`}
                      >
                        <input
                          type="checkbox"
                          checked={checked}
                          disabled={busy}
                          aria-label={`保存 ${level} 模板`}
                          onChange={() => toggleSaveLevel(level)}
                        />
                        <span className="import-vertebra-level">{level}</span>
                        <span className="import-vertebra-meta">
                          <span>{summarizeTemplateVariants(variants)}</span>
                        </span>
                      </label>
                    );
                  })}
                </div>
              </>
            )}
            <label
              className="import-overwrite-row"
              htmlFor={saveOverwriteId}
            >
              <input
                id={saveOverwriteId}
                type="checkbox"
                checked={saveOverwrite}
                disabled={busy}
                onChange={(event) => setSaveOverwrite(event.target.checked)}
              />
              <span>
                <span className="import-overwrite-title">覆盖同名模板组</span>
                <span className="dialog-hint">
                  关闭时同名模板组会保存失败；开启后覆盖库中同名模板组。
                </span>
              </span>
            </label>
            {saveMessage ? (
              <div
                className={
                  saveMessage.tone === 'success'
                    ? 'dialog-hint template-library-success'
                    : 'dialog-error'
                }
                role={saveMessage.tone === 'error' ? 'alert' : 'status'}
              >
                {saveMessage.text}
              </div>
            ) : null}
            <div className="template-library-save-actions">
              <button
                type="button"
                className="btn btn-sm btn-primary"
                disabled={saveDisabled}
                onClick={() => void handleSave()}
              >
                {busyAction === 'save' ? (
                  <>
                    <span className="spinner spinner-sm" /> 保存中…
                  </>
                ) : (
                  '保存到模板库'
                )}
              </button>
            </div>
          </div>
        ) : null}
      </div>

      <div className="template-library-list-head">
        <span className="field-label">共享模板组</span>
        {entriesState.status === 'loading' && entries.length > 0 ? (
          <span className="muted-inline">
            <span className="spinner spinner-sm" /> 刷新中…
          </span>
        ) : null}
      </div>

      {entriesState.status === 'loading' && entries.length === 0 ? (
        <div className="dialog-loading" role="status">
          <span className="spinner spinner-sm" /> 正在读取模板库…
        </div>
      ) : entriesState.status === 'error' ? (
        <div className="dialog-error template-library-error" role="alert">
          <span>读取模板库失败：{entriesState.error}</span>
          <button
            type="button"
            className="btn btn-xs"
            disabled={busy}
            onClick={() => void loadEntries()}
          >
            <Icon name="refresh" size={12} /> 重试
          </button>
        </div>
      ) : entries.length === 0 ? (
        <div className="dialog-empty template-library-empty">
          <Icon name="template" size={22} />
          <span>模板库为空</span>
          <span className="dialog-hint">
            可展开上方“保存当前对象模板到库”，将当前对象模板保存为共享模板组。
          </span>
        </div>
      ) : (
        <>
          <ul className="template-library-list">
            {entries.map((entry) => {
              const levels = libraryEntryLevels(entry);
              const selected = selectedEntryId === entry.id;
              return (
                <li
                  key={entry.id}
                  className={`template-library-entry ${
                    selected ? 'is-selected' : ''
                  }`}
                >
                  <div className="template-library-entry-main">
                    <label className="template-library-entry-select">
                      <input
                        type="radio"
                        name={`template-library-entry-${subject}`}
                        checked={selected}
                        disabled={busy}
                        aria-label={`选择模板组 ${entry.name}`}
                        onChange={() => selectEntry(entry)}
                      />
                      <span className="template-library-entry-text">
                        <span className="template-library-entry-name">
                          {entry.name}
                        </span>
                        <span className="template-library-entry-meta">
                          来源对象 {entry.source_subject} ·{' '}
                          {formatTemplateLibraryTime(entry.created_at)}
                        </span>
                        <span className="template-library-entry-levels">
                          {levels.length === 0 ? (
                            <span className="dialog-hint">无模板</span>
                          ) : (
                            levels.map((level) => (
                              <span
                                key={level}
                                className="template-library-level"
                              >
                                <strong>{level}</strong>{' '}
                                <span>
                                  {summarizeTemplateVariants(
                                    entry.templates?.[level] ?? [],
                                  )}
                                </span>
                              </span>
                            ))
                          )}
                        </span>
                      </span>
                    </label>
                    <button
                      type="button"
                      className="btn btn-xs btn-danger-ghost template-library-delete"
                      aria-label={`删除模板组 ${entry.name}`}
                      disabled={busy}
                      onClick={() => setDeleteTarget(entry)}
                    >
                      删除
                    </button>
                  </div>
                </li>
              );
            })}
          </ul>
          {selectedEntry ? (
            <div
              ref={importDockRef}
              className="template-library-import template-library-import-dock"
            >
              <div className="field-label">
                从“{selectedEntry.name}”导入到 {subject}（已选择{' '}
                {selectedImportLevels.length}/{selectedEntryLevels.length}）
              </div>
              {selectedEntryLevels.length === 0 ? (
                <div className="dialog-empty template-import-empty">
                  该模板组没有可导入的模板。
                </div>
              ) : (
                <div
                  className="import-vertebra-list"
                  role="group"
                  aria-label="选择要从模板库导入的椎体"
                >
                  {selectedEntryLevels.map((level) => {
                    const variants =
                      selectedEntry.templates?.[level] ?? [];
                    const checked = selectedImportLevels.includes(level);
                    const targetHas = hasTargetTemplate(level);
                    return (
                      <label
                        key={level}
                        className={`import-vertebra-row ${
                          checked ? 'is-checked' : ''
                        }`}
                      >
                        <input
                          type="checkbox"
                          checked={checked}
                          disabled={busy}
                          aria-label={`导入 ${level} 模板`}
                          onChange={() => toggleImportLevel(level)}
                        />
                        <span className="import-vertebra-level">{level}</span>
                        <span className="import-vertebra-meta">
                          <span>{summarizeTemplateVariants(variants)}</span>
                          {targetHas ? (
                            <span className="chip chip-yellow import-target-note">
                              {importOverwrite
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
              )}
              {selectedImportLevels.length === 0 ? (
                <div
                  className="dialog-hint import-selection-hint"
                  role="status"
                >
                  请至少选择一个椎体后再导入。
                </div>
              ) : null}
              <label
                className="import-overwrite-row"
                htmlFor={importOverwriteId}
              >
                <input
                  id={importOverwriteId}
                  type="checkbox"
                  checked={importOverwrite}
                  disabled={busy}
                  onChange={(event) =>
                    setImportOverwrite(event.target.checked)
                  }
                />
                <span>
                  <span className="import-overwrite-title">
                    覆盖目标中同来源模板
                  </span>
                  <span className="dialog-hint">
                    关闭时跳过目标已有的同来源模板；开启后以库模板覆盖。
                  </span>
                </span>
              </label>
              {importError ? (
                <div className="dialog-error" role="alert">
                  {importError}
                </div>
              ) : null}
              <div className="template-library-import-actions">
                <span
                  className={`import-overwrite-summary ${
                    importOverwrite ? 'is-overwrite' : ''
                  }`}
                  role="status"
                >
                  {importOverwriteSummary}
                </span>
                <button
                  type="button"
                  className="btn btn-primary btn-sm"
                  disabled={
                    busy ||
                    selectedEntryLevels.length === 0 ||
                    selectedImportLevels.length === 0
                  }
                  onClick={() => void handleImport()}
                >
                  {busyAction === 'import' ? (
                    <>
                      <span className="spinner spinner-sm" /> 导入中…
                    </>
                  ) : (
                    '导入模板'
                  )}
                </button>
              </div>
            </div>
          ) : null}
        </>
      )}

      {actionError ? (
        <div className="dialog-error" role="alert">
          {actionError}
        </div>
      ) : null}
      {actionMessage ? (
        <div className="dialog-hint template-library-success" role="status">
          {actionMessage}
        </div>
      ) : null}

      {deleteTarget ? (
        <ConfirmDialog
          title={`删除模板组“${deleteTarget.name}”？`}
          message={`将从共享模板库删除模板组“${deleteTarget.name}”（来源对象 ${deleteTarget.source_subject}）；不会修改任何对象中已保存的模板或标注。`}
          confirmLabel="删除"
          danger
          onCancel={() => setDeleteTarget(null)}
          onConfirm={() => void handleDeleteConfirm()}
        />
      ) : null}
    </div>
  );
}
