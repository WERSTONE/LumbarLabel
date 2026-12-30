import { useEffect, useMemo, useState, type FormEvent } from 'react';
import type { BranchRecord, FrameInfo } from '../api/types';
import {
  branchColor,
  branchLabel,
  BRANCH_ACTION_OPTIONS,
  BRANCH_PHASE_OPTIONS,
} from '../state';
import { Dropdown } from './Dropdown';
import { Icon } from './Icons';
import { Modal } from './Modal';

interface BranchesDialogProps {
  subject: string;
  series: string;
  branches: BranchRecord[];
  frames: FrameInfo[];
  currentFrame: string | null;
  onClose: () => void;
  onRefresh: () => Promise<BranchRecord[]>;
  onSave: (input: {
    action: string;
    phase: string;
    start: string;
    end: string;
    index?: number;
  }) => Promise<string | null>;
  onDelete: (index: number) => Promise<string | null>;
  onJump: (frameName: string) => void;
}

export function BranchesDialog({
  subject,
  series,
  branches,
  frames,
  currentFrame,
  onClose,
  onRefresh,
  onSave,
  onDelete,
  onJump,
}: BranchesDialogProps) {
  const currentStem = useMemo(() => {
    const frame = frames.find((item) => item.name === currentFrame || item.stem === currentFrame);
    return frame?.stem ?? frames[0]?.stem ?? '';
  }, [currentFrame, frames]);
  const [action, setAction] = useState('flexion');
  const [phase, setPhase] = useState('outbound');
  const [start, setStart] = useState(currentStem);
  const [end, setEnd] = useState(currentStem);
  const [editingIndex, setEditingIndex] = useState<number | null>(null);
  const [confirmDelete, setConfirmDelete] = useState<number | null>(null);
  const [busy, setBusy] = useState(false);
  const [refreshing, setRefreshing] = useState(false);
  const [error, setError] = useState<string | null>(null);

  useEffect(() => {
    let cancelled = false;
    setRefreshing(true);
    void onRefresh().finally(() => {
      if (!cancelled) setRefreshing(false);
    });
    return () => {
      cancelled = true;
    };
  }, [onRefresh]);

  const frameOptions = useMemo(() => {
    const options = frames.map((frame) => ({
      value: frame.stem || frame.name,
      label: frame.stem || frame.name,
    }));
    const seen = new Set(options.map((option) => option.value));
    for (const branch of branches) {
      for (const value of [branch.start, branch.end]) {
        if (value && !seen.has(value)) {
          seen.add(value);
          options.push({ value, label: value });
        }
      }
    }
    return options;
  }, [branches, frames]);

  const resetForm = () => {
    setAction('flexion');
    setPhase('outbound');
    setStart(currentStem);
    setEnd(currentStem);
    setEditingIndex(null);
    setError(null);
  };

  const beginEdit = (index: number, branch: BranchRecord) => {
    setEditingIndex(index);
    setAction(branch.action || 'flexion');
    setPhase(branch.phase || 'outbound');
    setStart(branch.start || currentStem);
    setEnd(branch.end || currentStem);
    setError(null);
  };

  const handleSubmit = async (event: FormEvent) => {
    event.preventDefault();
    if (busy) return;
    if (!start || !end) {
      setError('请选择起止帧。');
      return;
    }
    setBusy(true);
    setError(null);
    const result = await onSave({
      action,
      phase,
      start,
      end,
      index: editingIndex ?? undefined,
    });
    setBusy(false);
    if (result) {
      setError(result);
      return;
    }
    resetForm();
  };

  const handleDelete = async (index: number) => {
    if (busy) return;
    setBusy(true);
    setError(null);
    const result = await onDelete(index);
    setBusy(false);
    setConfirmDelete(null);
    if (result) {
      setError(result);
      return;
    }
    if (editingIndex === index) resetForm();
    else if (editingIndex !== null && editingIndex > index) setEditingIndex(editingIndex - 1);
  };

  return (
    <Modal title="动作分支" onClose={onClose} width={700} className="branches-modal">
      <div className="branch-dialog-meta">
        <span>
          {subject} · {series}
        </span>
        <span className="muted-inline">
          {refreshing ? '同步分支…' : `${branches.length} 个分支`}
        </span>
      </div>

      <form className="branch-form" onSubmit={handleSubmit}>
        <div className="branch-form-grid">
          <div className="field">
            <span className="field-label">动作</span>
            <Dropdown
              value={action}
              options={BRANCH_ACTION_OPTIONS}
              onChange={setAction}
              ariaLabel="分支动作"
              disabled={busy}
              dataAutofocus
            />
          </div>
          <div className="field">
            <span className="field-label">阶段</span>
            <Dropdown
              value={phase}
              options={BRANCH_PHASE_OPTIONS}
              onChange={setPhase}
              ariaLabel="分支阶段"
              disabled={busy}
            />
          </div>
          <div className="field">
            <span className="field-label">起始帧</span>
            <Dropdown
              value={start}
              options={frameOptions}
              onChange={setStart}
              ariaLabel="分支起始帧"
              disabled={busy || frameOptions.length === 0}
            />
          </div>
          <div className="field">
            <span className="field-label">结束帧</span>
            <Dropdown
              value={end}
              options={frameOptions}
              onChange={setEnd}
              ariaLabel="分支结束帧"
              disabled={busy || frameOptions.length === 0}
            />
          </div>
        </div>
        {error ? (
          <div className="dialog-error" role="alert">
            {error}
          </div>
        ) : null}
        <div className="branch-form-actions">
          {editingIndex !== null ? (
            <span className="branch-editing-chip">
              正在编辑 #{editingIndex + 1}
            </span>
          ) : (
            <span
              className="muted-inline branch-form-hint"
              title="两端帧之间的帧自动属于该分支"
            >
              两端帧之间自动归入
            </span>
          )}
          <span className="modal-actions-spacer" />
          {editingIndex !== null ? (
            <button type="button" className="btn btn-sm" disabled={busy} onClick={resetForm}>
              取消编辑
            </button>
          ) : null}
          <button type="submit" className="btn btn-primary btn-sm" disabled={busy}>
            <Icon name="branch" size={14} />
            {editingIndex !== null ? '保存修改' : '新建分支'}
          </button>
        </div>
      </form>

      <div className="branch-list" role="list" aria-label="现有分支">
        {branches.length === 0 ? (
          <div className="list-empty">还没有动作分支</div>
        ) : (
          branches.map((branch, index) => (
            <div
              key={`${branch.start}-${branch.end}-${index}`}
              className={`branch-row ${editingIndex === index ? 'is-editing' : ''}`}
              role="listitem"
            >
              <span
                className="branch-color-bar"
                style={{ backgroundColor: branchColor(branch) }}
                aria-hidden="true"
              />
              <span className="branch-row-label">{branchLabel(branch)}</span>
              <span className="branch-row-range">
                {branch.start || '—'} → {branch.end || '—'}
              </span>
              <div className="branch-row-actions">
                {confirmDelete === index ? (
                  <>
                    <span className="branch-confirm-text">删除？</span>
                    <button
                      type="button"
                      className="btn btn-xs btn-danger"
                      disabled={busy}
                      onClick={() => void handleDelete(index)}
                    >
                      确认
                    </button>
                    <button
                      type="button"
                      className="btn btn-xs"
                      disabled={busy}
                      onClick={() => setConfirmDelete(null)}
                    >
                      取消
                    </button>
                  </>
                ) : (
                  <>
                    <button
                      type="button"
                      className="btn btn-xs"
                      disabled={busy || !branch.start}
                      title="跳到分支起始帧"
                      onClick={() => {
                        const target =
                          frames.find(
                            (frame) =>
                              frame.stem === branch.start || frame.name === branch.start,
                          )?.name ?? branch.start;
                        onJump(target);
                        onClose();
                      }}
                    >
                      跳转
                    </button>
                    <button
                      type="button"
                      className="btn btn-xs"
                      disabled={busy}
                      onClick={() => beginEdit(index, branch)}
                    >
                      编辑
                    </button>
                    <button
                      type="button"
                      className="btn btn-xs btn-danger"
                      disabled={busy}
                      onClick={() => setConfirmDelete(index)}
                    >
                      删除
                    </button>
                  </>
                )}
              </div>
            </div>
          ))
        )}
      </div>
    </Modal>
  );
}
