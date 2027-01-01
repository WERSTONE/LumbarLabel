import { useCallback, useEffect, useRef, useState } from 'react';
import {
  cancelAgentJob,
  errorMessage,
  fetchAgentConfig,
  fetchAgentJob,
  fetchAgentJobs,
  pauseAgentJob,
  resumeAgentJob,
  retryAgentJob,
  startAgentJob,
  testAgentCapabilities,
  testAgentConnection,
  updateAgentConfig,
} from '../api/client';
import type {
  AgentCapabilityTestResult,
  AgentConfig,
  AgentConfigUpdate,
  AgentJobRequest,
  AgentJobSnapshot,
  AgentTestResult,
} from '../api/types';

interface UseAgentOptions {
  subject: string | null;
  repeat?: string | null;
  onJobFinished?: (job: AgentJobSnapshot) => void;
}

const POLL_INTERVAL_MS = 600;
const ADJUST_POLL_INTERVAL_MS = 350;
const POLL_ERROR_LIMIT = 4;

function pollIntervalFor(job: AgentJobSnapshot | null): number {
  return job?.task === 'adjust_annotation' ? ADJUST_POLL_INTERVAL_MS : POLL_INTERVAL_MS;
}

function sameScope(
  job: AgentJobSnapshot,
  subject: string | null,
  repeat: string | null,
): boolean {
  return job.subject === subject && (job.repeat ?? null) === repeat;
}

export function useAgent({ subject, repeat = null, onJobFinished }: UseAgentOptions) {
  const scopeRepeat = repeat ?? null;
  const [config, setConfig] = useState<AgentConfig | null>(null);
  const [configLoading, setConfigLoading] = useState(false);
  const [configError, setConfigError] = useState<string | null>(null);
  const [job, setJob] = useState<AgentJobSnapshot | null>(null);
  const [activeJob, setActiveJob] = useState<AgentJobSnapshot | null>(null);
  const [recentJobs, setRecentJobs] = useState<AgentJobSnapshot[]>([]);
  const [activeJobId, setActiveJobId] = useState<string | null>(null);
  const [starting, setStarting] = useState(false);
  const [startError, setStartError] = useState<string | null>(null);
  const [pollError, setPollError] = useState<string | null>(null);
  const [pollRetryKey, setPollRetryKey] = useState(0);
  const activeJobIdRef = useRef<string | null>(null);
  const activeJobRef = useRef<AgentJobSnapshot | null>(null);
  const startingRef = useRef(false);
  const onJobFinishedRef = useRef(onJobFinished);
  onJobFinishedRef.current = onJobFinished;
  activeJobIdRef.current = activeJobId;
  const setActiveJobSnapshot = useCallback((next: AgentJobSnapshot | null) => {
    activeJobRef.current = next;
    setActiveJob(next);
  }, []);
  const scopeRef = useRef({ subject, repeat: scopeRepeat });
  scopeRef.current = { subject, repeat: scopeRepeat };

  const loadConfig = useCallback(async () => {
    setConfigLoading(true);
    try {
      const next = await fetchAgentConfig();
      setConfig(next);
      setConfigError(null);
    } catch (error) {
      setConfigError(errorMessage(error));
    } finally {
      setConfigLoading(false);
    }
  }, []);

  const loadJobs = useCallback(async (subjectName: string, repeatScope: string | null) => {
    try {
      const response = await fetchAgentJobs(subjectName, 8);
      if (scopeRef.current.subject !== subjectName || scopeRef.current.repeat !== repeatScope) {
        return;
      }
      const scoped = response.jobs.filter(
        (item) => (item.repeat ?? null) === repeatScope,
      );
      setRecentJobs(scoped);
      if (!activeJobIdRef.current) {
        const running = scoped.find(
          (item) => item.status === 'queued' || item.status === 'running',
        );
        if (running) {
          activeJobIdRef.current = running.id;
          setActiveJobId(running.id);
          setActiveJobSnapshot(running);
        }
        setJob((previous) =>
          previous && sameScope(previous, subjectName, repeatScope)
            ? previous
            : running ?? scoped[0] ?? null,
        );
      } else if (
        activeJobRef.current &&
        sameScope(activeJobRef.current, subjectName, repeatScope)
      ) {
        setJob(activeJobRef.current);
      }
    } catch {
      // Recent jobs are optional; the panel still works without them.
    }
  }, [setActiveJobSnapshot]);

  useEffect(() => {
    void loadConfig();
  }, [loadConfig]);

  useEffect(() => {
    setStartError(null);
    setPollError(null);
    setRecentJobs([]);
    if (!subject) {
      setJob((previous) =>
        previous && previous.subject === subject ? previous : null,
      );
      return;
    }
    setJob((previous) => {
      if (
        activeJobRef.current &&
        sameScope(activeJobRef.current, subject, scopeRepeat)
      ) {
        return activeJobRef.current;
      }
      return previous && sameScope(previous, subject, scopeRepeat) ? previous : null;
    });
    void loadJobs(subject, scopeRepeat);
    if (configError) void loadConfig();
    // configError is checked only to retry after the API becomes available.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [subject, scopeRepeat]);

  // Poll the active job until it reaches a terminal state.
  useEffect(() => {
    if (!activeJobId) return;
    let disposed = false;
    let timer = 0;
    let failures = 0;
    const poll = async () => {
      try {
        const next = await fetchAgentJob(activeJobId);
        if (disposed) return;
        failures = 0;
        setPollError(null);
        const currentScope = scopeRef.current;
        const inScope = sameScope(next, currentScope.subject, currentScope.repeat);
        if (next.status === 'queued' || next.status === 'running') {
          setActiveJobSnapshot(next);
          if (inScope) setJob(next);
          if (inScope) {
            setRecentJobs((list) => {
              if (!list.some((item) => item.id === next.id)) return list;
              return list.map((item) => (item.id === next.id ? next : item));
            });
          }
          timer = window.setTimeout(() => void poll(), pollIntervalFor(next));
          return;
        }
        setActiveJobId(null);
        activeJobIdRef.current = null;
        setActiveJobSnapshot(null);
        if (inScope) {
          setJob(next);
          setRecentJobs((list) => {
            const exists = list.some((item) => item.id === next.id);
            return exists
              ? list.map((item) => (item.id === next.id ? next : item))
              : [next, ...list].slice(0, 8);
          });
        }
        onJobFinishedRef.current?.(next);
      } catch (error) {
        if (disposed) return;
        failures += 1;
        if (failures >= POLL_ERROR_LIMIT) {
          // Keep the job id so the user can retry polling or stop the job.
          setPollError(`无法刷新任务状态：${errorMessage(error)}`);
          return;
        }
        timer = window.setTimeout(() => void poll(), pollIntervalFor(activeJobRef.current) * 2);
      }
    };
    timer = window.setTimeout(
      () => void poll(),
      activeJobRef.current?.task === 'adjust_annotation' ? 180 : 220,
    );
    return () => {
      disposed = true;
      window.clearTimeout(timer);
    };
  }, [activeJobId, pollRetryKey, setActiveJobSnapshot]);

  const retryPoll = useCallback(() => {
    if (!activeJobIdRef.current) return;
    setPollError(null);
    setPollRetryKey((value) => value + 1);
  }, []);

  const saveConfig = useCallback(async (update: AgentConfigUpdate): Promise<AgentConfig> => {
    const next = await updateAgentConfig(update);
    setConfig(next);
    setConfigError(null);
    try {
      const fresh = await fetchAgentConfig();
      setConfig(fresh);
      return fresh;
    } catch {
      return next;
    }
  }, []);

  const testConnection = useCallback(
    async (overrides: {
      base_url?: string;
      model?: string;
      api_key?: string;
    }): Promise<AgentTestResult> => testAgentConnection(overrides),
    [],
  );

  const testCapabilities = useCallback(
    async (overrides: {
      base_url?: string;
      model?: string;
      api_key?: string;
    }): Promise<AgentCapabilityTestResult> => testAgentCapabilities(overrides),
    [],
  );

  const startJob = useCallback(async (request: AgentJobRequest): Promise<string | null> => {
    if (activeJobIdRef.current || startingRef.current) {
      const message = '已有 AI 助手任务正在运行';
      setStartError(message);
      return message;
    }
    startingRef.current = true;
    setStarting(true);
    setStartError(null);
    setPollError(null);
    try {
      const created = await startAgentJob(request);
      setActiveJobSnapshot(created);
      setActiveJobId(created.id);
      activeJobIdRef.current = created.id;
      if (
        scopeRef.current.subject === created.subject &&
        scopeRef.current.repeat === (created.repeat ?? null)
      ) {
        setJob(created);
        setRecentJobs((list) => [
          created,
          ...list.filter((item) => item.id !== created.id),
        ].slice(0, 8));
      }
      return null;
    } catch (error) {
      const message = errorMessage(error);
      setStartError(message);
      return message;
    } finally {
      startingRef.current = false;
      setStarting(false);
    }
  }, [setActiveJobSnapshot]);

  const retryJob = useCallback(async (jobId: string): Promise<string | null> => {
    if (activeJobIdRef.current) {
      const message = '已有 AI 助手任务正在运行';
      setStartError(message);
      return message;
    }
    if (startingRef.current) {
      const message = '正在启动 AI 助手任务';
      setStartError(message);
      return message;
    }
    startingRef.current = true;
    setStarting(true);
    setStartError(null);
    setPollError(null);
    try {
      const created = await retryAgentJob(jobId);
      setActiveJobSnapshot(created);
      setActiveJobId(created.id);
      activeJobIdRef.current = created.id;
      if (
        scopeRef.current.subject === created.subject &&
        scopeRef.current.repeat === (created.repeat ?? null)
      ) {
        setJob(created);
        setRecentJobs((list) => [
          created,
          ...list.filter((item) => item.id !== created.id),
        ].slice(0, 8));
      }
      return null;
    } catch (error) {
      const message = errorMessage(error);
      setStartError(message);
      return message;
    } finally {
      startingRef.current = false;
      setStarting(false);
    }
  }, [setActiveJobSnapshot]);

  const cancelJob = useCallback(async (): Promise<string | null> => {
    const current = activeJobIdRef.current;
    if (!current) return null;
    try {
      const next = await cancelAgentJob(current);
      const currentScope = scopeRef.current;
      if (sameScope(next, currentScope.subject, currentScope.repeat)) {
        setJob(next);
      }
      setPollError(null);
      if (next.status === 'queued' || next.status === 'running') {
        setActiveJobSnapshot(next);
        setPollRetryKey((value) => value + 1);
      } else {
        setActiveJobId(null);
        activeJobIdRef.current = null;
        setActiveJobSnapshot(null);
      }
      return null;
    } catch (error) {
      const message = errorMessage(error);
      setStartError(message);
      return message;
    }
  }, [setActiveJobSnapshot]);

  const pauseJob = useCallback(async (): Promise<string | null> => {
    const current = activeJobIdRef.current;
    if (!current) return null;
    try {
      const next = await pauseAgentJob(current);
      const currentScope = scopeRef.current;
      if (sameScope(next, currentScope.subject, currentScope.repeat)) {
        setJob(next);
        setRecentJobs((list) =>
          list.some((item) => item.id === next.id)
            ? list.map((item) => (item.id === next.id ? next : item))
            : list,
        );
      }
      setPollError(null);
      if (next.status === 'queued' || next.status === 'running') {
        setActiveJobSnapshot(next);
        setPollRetryKey((value) => value + 1);
      } else {
        setActiveJobId(null);
        activeJobIdRef.current = null;
        setActiveJobSnapshot(null);
      }
      return null;
    } catch (error) {
      const message = errorMessage(error);
      setStartError(message);
      return message;
    }
  }, [setActiveJobSnapshot]);

  const resumeJob = useCallback(async (): Promise<string | null> => {
    const current = activeJobIdRef.current;
    if (!current) return null;
    try {
      const next = await resumeAgentJob(current);
      const currentScope = scopeRef.current;
      if (sameScope(next, currentScope.subject, currentScope.repeat)) {
        setJob(next);
        setRecentJobs((list) =>
          list.some((item) => item.id === next.id)
            ? list.map((item) => (item.id === next.id ? next : item))
            : list,
        );
      }
      setPollError(null);
      if (next.status === 'queued' || next.status === 'running') {
        setActiveJobSnapshot(next);
        setPollRetryKey((value) => value + 1);
      } else {
        setActiveJobId(null);
        activeJobIdRef.current = null;
        setActiveJobSnapshot(null);
      }
      return null;
    } catch (error) {
      const message = errorMessage(error);
      setStartError(message);
      return message;
    }
  }, [setActiveJobSnapshot]);

  const selectJob = useCallback((next: AgentJobSnapshot) => {
    if (activeJobIdRef.current) return;
    if (!sameScope(next, scopeRef.current.subject, scopeRef.current.repeat)) return;
    setJob(next);
  }, []);

  const clearJob = useCallback(() => {
    if (activeJobIdRef.current) return;
    setJob(null);
  }, []);

  const clearStartError = useCallback(() => setStartError(null), []);

  return {
    config,
    configLoading,
    configError,
    job,
    activeJob,
    recentJobs,
    starting,
    startError,
    pollError,
    loadConfig,
    loadJobs,
    saveConfig,
    testConnection,
    testCapabilities,
    startJob,
    retryJob,
    cancelJob,
    pauseJob,
    resumeJob,
    retryPoll,
    selectJob,
    clearJob,
    clearStartError,
  };
}

export type AgentState = ReturnType<typeof useAgent>;
