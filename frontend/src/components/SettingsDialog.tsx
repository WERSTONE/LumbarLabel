import { useEffect, useRef, useState, type FormEvent } from 'react';
import { errorMessage, fetchHealth, fetchMcpConfig } from '../api/client';
import { pickDataDirectory } from '../dataDirectory';
import type {
  AgentCapabilityTestResult,
  AgentConfig,
  AgentConfigUpdate,
  AgentTestResult,
} from '../api/types';
import { useDataRootScan } from '../hooks/useDataRootScan';
import { formatMcpCommand } from '../lib/mcpConfig';
import { ConfirmDialog } from './ConfirmDialog';
import { DataRootScanStatus } from './DataRootScanStatus';
import { Dropdown } from './Dropdown';
import { Icon } from './Icons';
import { Modal } from './Modal';

interface SettingsDialogProps {
  dataRoot?: string;
  onChangeDataRoot?: (path: string) => Promise<void>;
  config: AgentConfig | null;
  configLoading: boolean;
  configError: string | null;
  onClose: () => void;
  onRetryConfig: () => void;
  onSave: (update: AgentConfigUpdate) => Promise<AgentConfig>;
  onTest: (overrides: {
    base_url?: string;
    model?: string;
    api_key?: string;
  }) => Promise<AgentTestResult>;
  onTestCapabilities: (overrides: {
    base_url?: string;
    model?: string;
    api_key?: string;
  }) => Promise<AgentCapabilityTestResult>;
  onOpenMcpConfig?: () => void;
}

interface TestState {
  ok: boolean;
  text: string;
}

const PROVIDER_PRESETS = {
  openai: {
    label: 'OpenAI',
    baseUrl: 'https://api.openai.com/v1',
    model: 'gpt-4.1-mini',
  },
  bigmodel: {
    label: 'BigModel',
    baseUrl: 'https://open.bigmodel.cn/api/paas/v4',
    model: 'glm-4.6v-flash',
  },
  dashscope: {
    label: 'DashScope',
    baseUrl: 'https://dashscope.aliyuncs.com/compatible-mode/v1',
    model: 'qwen3-vl-plus',
  },
  ollama: {
    label: 'Ollama 本地',
    baseUrl: 'http://127.0.0.1:11434/v1',
    model: 'qwen2.5vl',
  },
  opencodeGo: {
    label: 'OpenCode Go',
    baseUrl: 'https://opencode.ai/inference/go/openai/v1',
    model: 'deepseek-v4.1-flash',
  },
} as const;

type ProviderPreset = 'custom' | keyof typeof PROVIDER_PRESETS;

const PRESET_OPTIONS = [
  { value: 'custom', label: '自定义' },
  ...Object.entries(PROVIDER_PRESETS).map(([value, item]) => ({
    value,
    label: item.label,
  })),
];

function normalizeBase(url: string): string {
  return url.trim().replace(/\/+$/, '');
}

function detectPreset(baseUrl: string): ProviderPreset {
  const normalized = normalizeBase(baseUrl);
  for (const [key, item] of Object.entries(PROVIDER_PRESETS)) {
    if (normalizeBase(item.baseUrl) === normalized) return key as ProviderPreset;
  }
  return 'custom';
}

function validateMaxSteps(value: string): string | null {
  const trimmed = value.trim();
  if (!/^\d+$/.test(trimmed)) return '最大步骤需为 2–40 的整数';
  const parsed = Number(trimmed);
  if (!Number.isInteger(parsed) || parsed < 2 || parsed > 40) {
    return '最大步骤需为 2–40 的整数';
  }
  return null;
}

async function copyText(text: string): Promise<boolean> {
  try {
    if (navigator.clipboard?.writeText) {
      await navigator.clipboard.writeText(text);
      return true;
    }
    const input = document.createElement('textarea');
    input.value = text;
    input.style.position = 'fixed';
    input.style.opacity = '0';
    document.body.appendChild(input);
    input.select();
    const ok = document.execCommand?.('copy') ?? false;
    input.remove();
    return ok;
  } catch {
    return false;
  }
}

const MCP_FALLBACK_COMMAND =
  'cargo run --manifest-path backend/Cargo.toml -p lumbarlabel-mcp -- --stdio';

export function SettingsDialog({
  dataRoot: dataRootProp,
  onChangeDataRoot,
  config,
  configLoading,
  configError,
  onClose,
  onRetryConfig,
  onSave,
  onTest,
  onTestCapabilities,
  onOpenMcpConfig,
}: SettingsDialogProps) {
  const initialStatePreset = detectPreset(config?.base_url ?? '');
  const [initialized, setInitialized] = useState(() => Boolean(config));
  const [enabled, setEnabled] = useState(() => config?.enabled ?? false);
  const [preset, setPreset] = useState<ProviderPreset>(() => initialStatePreset);
  const [baseUrl, setBaseUrl] = useState(() => config?.base_url ?? '');
  const [model, setModel] = useState(() => config?.model ?? '');
  const [apiKey, setApiKey] = useState('');
  const [clearKey, setClearKey] = useState(false);
  const [confirmClearKey, setConfirmClearKey] = useState(false);
  const [keyNotice, setKeyNotice] = useState<string | null>(null);
  const [maxSteps, setMaxSteps] = useState(() =>
    config ? String(config.max_steps) : '24',
  );
  const [saving, setSaving] = useState(false);
  const [testing, setTesting] = useState(false);
  const [testingCapabilities, setTestingCapabilities] = useState(false);
  const [testState, setTestState] = useState<TestState | null>(null);
  const [saveError, setSaveError] = useState<string | null>(null);
  const [dataRoot, setDataRoot] = useState<string>(dataRootProp ?? '');
  const [version, setVersion] = useState<string>('');
  const [dataRootError, setDataRootError] = useState(false);
  const [dataRootProblem, setDataRootProblem] = useState<string | null>(null);
  const [dataRootChangeError, setDataRootChangeError] = useState<string | null>(null);
  const [dataRootSuccess, setDataRootSuccess] = useState<string | null>(null);
  const [changingRoot, setChangingRoot] = useState(false);
  const [copiedRoot, setCopiedRoot] = useState(false);
  const [copiedMcp, setCopiedMcp] = useState(false);
  const [mcpCommand, setMcpCommand] = useState('');
  const [mcpLoading, setMcpLoading] = useState(true);
  const [mcpFailed, setMcpFailed] = useState(false);
  const baseUrlInputRef = useRef<HTMLInputElement>(null);
  const clearButtonRef = useRef<HTMLButtonElement>(null);
  const initialFocusRef = useRef(false);
  const customValuesRef = useRef<{ baseUrl: string; model: string } | null>(
    config && initialStatePreset === 'custom'
      ? { baseUrl: config.base_url, model: config.model }
      : null,
  );
  const { scanState, retryScan } = useDataRootScan(
    dataRootError ? undefined : dataRootProp ?? dataRoot,
  );

  useEffect(() => {
    if (config && !initialized) {
      const detected = detectPreset(config.base_url);
      setEnabled(config.enabled);
      setPreset(detected);
      setBaseUrl(config.base_url);
      setModel(config.model);
      setMaxSteps(String(config.max_steps));
      customValuesRef.current =
        detected === 'custom'
          ? {
              baseUrl: config.base_url,
              model: config.model,
            }
          : null;
      setInitialized(true);
    }
  }, [config, initialized]);

  useEffect(() => {
    if (!initialized || initialFocusRef.current) return;
    initialFocusRef.current = true;
    const frame = window.requestAnimationFrame(() => {
      const input = baseUrlInputRef.current;
      if (input && !input.disabled) input.focus();
    });
    return () => window.cancelAnimationFrame(frame);
  }, [initialized]);

  useEffect(() => {
    let cancelled = false;
    setMcpLoading(true);
    setMcpFailed(false);
    void fetchMcpConfig('claude')
      .then((response) => {
        if (cancelled) return;
        const command =
          response && typeof response.command === 'string'
            ? formatMcpCommand(response.command, response.args ?? [])
            : '';
        if (!command) {
          setMcpCommand('');
          setMcpFailed(true);
          return;
        }
        setMcpCommand(command);
        setMcpFailed(false);
      })
      .catch(() => {
        if (cancelled) return;
        setMcpCommand('');
        setMcpFailed(true);
      })
      .finally(() => {
        if (!cancelled) setMcpLoading(false);
      });
    return () => {
      cancelled = true;
    };
  }, []);

  useEffect(() => {
    setTestState(null);
    setSaveError(null);
  }, [baseUrl, model, apiKey]);

  useEffect(() => {
    let cancelled = false;
    if (dataRootProp !== undefined) {
      setDataRoot(dataRootProp);
      setDataRootError(false);
      setDataRootProblem(null);
    }
    void fetchHealth()
      .then((health) => {
        if (cancelled) return;
        if (dataRootProp === undefined) setDataRoot(health.data_root ?? '');
        setVersion(health.version ?? '');
        const problem = health.data_root_error ?? null;
        setDataRootProblem(problem);
        setDataRootError(Boolean(problem));
      })
      .catch(() => {
        if (!cancelled && dataRootProp === undefined) setDataRootError(true);
      });
    return () => {
      cancelled = true;
    };
  }, [dataRootProp]);

  const testBusy = testing || testingCapabilities;
  const envKey = config?.key_source === 'env';
  const fileKey = config?.key_source === 'file' && config?.has_api_key;
  const baseChanged =
    Boolean(config) && normalizeBase(baseUrl) !== normalizeBase(config?.base_url ?? '');
  const keyPlaceholder = envKey
    ? '由环境变量提供'
    : clearKey
      ? '保存后清除已保存的 Key'
      : fileKey
        ? baseChanged
          ? '地址已变更，请重新输入 Key（留空清除旧 Key）'
          : '已保存，留空不变'
        : '可选（本地可留空）';

  const changeBaseUrl = (nextBase: string) => {
    const previous = normalizeBase(baseUrl);
    const next = normalizeBase(nextBase);
    setBaseUrl(nextBase);
    if (previous !== next) {
      setApiKey('');
      setClearKey(false);
      setConfirmClearKey(false);
      if (config && next !== normalizeBase(config.base_url)) {
        setKeyNotice(
          'Base URL 已变更，请重新输入 Key；旧 Key 不会发送到新地址，留空保存将清除。',
        );
      } else {
        setKeyNotice(null);
      }
    }
  };

  const handleBaseUrlInput = (value: string) => {
    setPreset('custom');
    customValuesRef.current = { baseUrl: value, model };
    changeBaseUrl(value);
  };

  const handleModelInput = (value: string) => {
    setPreset('custom');
    setModel(value);
    customValuesRef.current = { baseUrl, model: value };
  };

  const baseUrlError = enabled && baseUrl.trim() === '' ? '请填写 Base URL' : null;
  const modelError = enabled && model.trim() === '' ? '请填写模型名称' : null;
  const maxStepsError = validateMaxSteps(maxSteps);
  const validationError = baseUrlError ?? modelError ?? maxStepsError;

  const handleSave = async (event: FormEvent) => {
    event.preventDefault();
    if (saving || testBusy || validationError) return;
    setSaving(true);
    setSaveError(null);
    try {
      const update: AgentConfigUpdate = {
        enabled,
        base_url: baseUrl.trim(),
        model: model.trim(),
        max_steps: Number(maxSteps.trim()),
      };
      if (!envKey) {
        if (clearKey) update.clear_api_key = true;
        else if (apiKey.trim()) update.api_key = apiKey.trim();
      }
      await onSave(update);
      onClose();
    } catch (error) {
      setSaveError(errorMessage(error));
    } finally {
      setSaving(false);
    }
  };

  const handlePresetChange = (value: string) => {
    const next = value as ProviderPreset;
    setPreset(next);
    if (next !== 'custom') {
      const item = PROVIDER_PRESETS[next];
      changeBaseUrl(item.baseUrl);
      setModel(item.model);
    } else if (customValuesRef.current) {
      const custom = customValuesRef.current;
      changeBaseUrl(custom.baseUrl);
      setModel(custom.model);
    } else {
      customValuesRef.current = { baseUrl, model };
    }
  };

  const handleTest = async () => {
    if (testBusy || saving) return;
    setTesting(true);
    setTestState(null);
    try {
      const overrides: { base_url?: string; model?: string; api_key?: string } = {
        base_url: baseUrl.trim(),
        model: model.trim(),
      };
      if (!envKey && apiKey.trim()) overrides.api_key = apiKey.trim();
      const result = await onTest(overrides);
      if (result.ok) {
        setTestState({ ok: true, text: result.message || '连接成功' });
      } else {
        setTestState({ ok: false, text: result.error || '连接失败' });
      }
    } catch (error) {
      setTestState({ ok: false, text: errorMessage(error) });
    } finally {
      setTesting(false);
    }
  };

  const handleTestCapabilities = async () => {
    if (testBusy || saving) return;
    setTestingCapabilities(true);
    setTestState(null);
    try {
      const overrides: { base_url?: string; model?: string; api_key?: string } = {
        base_url: baseUrl.trim(),
        model: model.trim(),
      };
      if (!envKey && apiKey.trim()) overrides.api_key = apiKey.trim();
      const result = await onTestCapabilities(overrides);
      if (result.ok) {
        setTestState({ ok: true, text: '图像与工具正常' });
      } else {
        setTestState({
          ok: false,
          text: result.message || result.error || '图像与工具异常',
        });
      }
    } catch (error) {
      setTestState({ ok: false, text: errorMessage(error) });
    } finally {
      setTestingCapabilities(false);
    }
  };

  const handleCopyRoot = async () => {
    if (!dataRoot) return;
    const ok = await copyText(dataRoot);
    setCopiedRoot(ok);
    if (ok) window.setTimeout(() => setCopiedRoot(false), 1600);
  };

  const mcpDisplayCommand = mcpCommand || MCP_FALLBACK_COMMAND;

  const handleCopyMcp = async () => {
    if (mcpLoading) return;
    const ok = await copyText(mcpDisplayCommand);
    setCopiedMcp(ok);
    if (ok) window.setTimeout(() => setCopiedMcp(false), 1600);
  };

  const isDirty = (() => {
    if (!config) {
      return (
        enabled ||
        baseUrl.trim() !== '' ||
        model.trim() !== '' ||
        maxSteps.trim() !== '12' ||
        clearKey ||
        apiKey.trim() !== ''
      );
    }
    return (
      enabled !== config.enabled ||
      normalizeBase(baseUrl) !== normalizeBase(config.base_url) ||
      model.trim() !== (config.model ?? '').trim() ||
      maxSteps.trim() !== String(config.max_steps) ||
      clearKey ||
      apiKey.trim() !== ''
    );
  })();

  const focusClearButton = () => {
    window.requestAnimationFrame(() => {
      const button = clearButtonRef.current;
      if (button && !button.disabled) button.focus();
    });
  };

  const cancelClearKey = () => {
    setConfirmClearKey(false);
    focusClearButton();
  };

  const confirmClearApiKey = () => {
    setApiKey('');
    setClearKey(true);
    setConfirmClearKey(false);
    setTestState(null);
    setKeyNotice('保存后将清除已保存的 Key。');
    focusClearButton();
  };

  const toggleClearKey = () => {
    if (clearKey) {
      setClearKey(false);
      setKeyNotice(null);
      return;
    }
    clearButtonRef.current?.focus();
    setConfirmClearKey(true);
  };

  const handleChangeRoot = async () => {
    if (!onChangeDataRoot || changingRoot) return;
    const selected = await pickDataDirectory(dataRoot);
    if (!selected) return;
    if (selected === dataRoot) {
      setDataRootChangeError('当前已是该数据目录');
      return;
    }
    const hadUnsavedAiChanges = isDirty;
    setChangingRoot(true);
    setDataRootChangeError(null);
    setDataRootSuccess(null);
    try {
      await onChangeDataRoot(selected);
      setDataRoot(selected);
      setDataRootError(false);
      setDataRootProblem(null);
      if (!hadUnsavedAiChanges) {
        onClose();
        return;
      }
      setDataRootSuccess(
        `已切换到新数据目录：${selected}。未保存的 AI 设置已保留。`,
      );
    } catch (error) {
      setDataRootChangeError(errorMessage(error));
    } finally {
      setChangingRoot(false);
    }
  };

  const canSave = initialized && !saving && !changingRoot && !testBusy && !validationError;
  let saveDisabledReason: string | null = null;
  if (!initialized) {
    saveDisabledReason = configLoading ? '正在载入配置…' : '配置未加载，暂不可保存';
  } else if (saving) {
    saveDisabledReason = '正在保存…';
  } else if (changingRoot) {
    saveDisabledReason = '正在切换目录…';
  } else if (testBusy) {
    saveDisabledReason = '测试中，暂不可保存';
  } else if (validationError) {
    saveDisabledReason = validationError;
  }

  return (
    <>
      <Modal
        title="设置"
        onClose={onClose}
        width={520}
        className="settings-modal"
        closeDisabled={saving}
      >
        <form className="settings-form" onSubmit={handleSave} noValidate>
          <div className="settings-scroll">
        <section className="settings-section" aria-label="AI 助手设置">
          <div className="settings-section-head">
            <span className="settings-title">AI 助手</span>
            <div className="settings-switch-row">
              <span className="settings-switch-label" id="settings-enabled-label">
                启用 AI 助手
              </span>
              <button
                type="button"
                role="switch"
                aria-checked={enabled}
                aria-labelledby="settings-enabled-label"
                aria-label="启用 AI 助手"
                className={`settings-switch ${enabled ? 'is-on' : ''}`}
                disabled={!initialized || saving || testBusy}
                onClick={() => setEnabled((value) => !value)}
              >
                <span className="settings-switch-thumb" />
              </button>
            </div>
          </div>

          {configError ? (
            <div className="dialog-error settings-inline-error" role="alert">
              <span>{configError}</span>
              <button type="button" className="btn btn-xs" onClick={onRetryConfig}>
                重试
              </button>
            </div>
          ) : null}

          {!initialized ? (
            <div className="settings-loading">
              <span className="spinner spinner-sm" />
              {configLoading ? '正在载入配置…' : '无法读取配置'}
            </div>
          ) : (
            <>
              <div className="field">
                <span className="field-label">服务预设</span>
                <Dropdown
                  value={preset}
                  options={PRESET_OPTIONS}
                  onChange={handlePresetChange}
                  ariaLabel="服务预设"
                  className="settings-preset-dropdown"
                  disabled={saving || testBusy}
                />
              </div>

              <div className="field">
                <label className="field-label" htmlFor="settings-base-url">
                  Base URL
                </label>
                <input
                  ref={baseUrlInputRef}
                  id="settings-base-url"
                  className="text-input"
                  type="url"
                  value={baseUrl}
                  spellCheck={false}
                  placeholder="https://api.openai.com/v1"
                  disabled={saving || testBusy}
                  data-autofocus
                  aria-invalid={baseUrlError ? true : undefined}
                  onChange={(event) => handleBaseUrlInput(event.target.value)}
                />
                {baseUrlError ? (
                  <span className="settings-field-error" role="alert">
                    {baseUrlError}
                  </span>
                ) : null}
                {baseChanged ? (
                  <span className="settings-key-notice">
                    Base URL 已相对已保存配置变更；旧 API Key 不会发送到新服务地址。
                  </span>
                ) : null}
              </div>

              <div className="settings-grid">
                <div className="field">
                  <label className="field-label" htmlFor="settings-model">
                    模型
                  </label>
                  <input
                    id="settings-model"
                    className="text-input"
                    type="text"
                    value={model}
                    spellCheck={false}
                    placeholder="支持图像输入的模型"
                    disabled={saving || testBusy}
                    aria-invalid={modelError ? true : undefined}
                    onChange={(event) => handleModelInput(event.target.value)}
                  />
                  {modelError ? (
                    <span className="settings-field-error" role="alert">
                      {modelError}
                    </span>
                  ) : null}
                </div>
                <div className="field settings-steps-field">
                  <label className="field-label" htmlFor="settings-max-steps">
                    最大步骤
                  </label>
                  <input
                    id="settings-max-steps"
                    className="text-input"
                    type="number"
                    min={2}
                    max={40}
                    step={1}
                    inputMode="numeric"
                    value={maxSteps}
                    disabled={saving || testBusy}
                    aria-invalid={maxStepsError ? true : undefined}
                    aria-describedby={maxStepsError ? 'settings-max-steps-error' : undefined}
                    onChange={(event) => setMaxSteps(event.target.value)}
                  />
                  {maxStepsError ? (
                    <span
                      id="settings-max-steps-error"
                      className="settings-field-error"
                      role="alert"
                    >
                      {maxStepsError}
                    </span>
                  ) : null}
                </div>
              </div>

              <div className="field">
                <div className="settings-field-head">
                  <label className="field-label" htmlFor="settings-api-key">
                    API Key
                  </label>
                  {fileKey ? (
                    <button
                      ref={clearButtonRef}
                      type="button"
                      className="link-btn settings-clear-key"
                      disabled={saving || testBusy}
                      onClick={toggleClearKey}
                    >
                      {clearKey ? '撤销清除' : '清除'}
                    </button>
                  ) : null}
                </div>
                {keyNotice ? (
                  <span className="settings-key-notice" role="status">
                    {keyNotice}
                  </span>
                ) : null}
                <input
                  id="settings-api-key"
                  className="text-input"
                  type="password"
                  value={apiKey}
                  autoComplete="off"
                  spellCheck={false}
                  placeholder={keyPlaceholder}
                  disabled={envKey || saving || testBusy}
                  onChange={(event) => {
                    setApiKey(event.target.value);
                    if (event.target.value) {
                      setClearKey(false);
                      setKeyNotice(null);
                    }
                  }}
                />
              </div>

              <div className="settings-test-row">
                <button
                  type="button"
                  className="btn btn-sm"
                  aria-busy={testing}
                  disabled={testBusy || saving || baseUrl.trim() === ''}
                  onClick={() => void handleTest()}
                >
                  {testing ? <span className="spinner spinner-sm" /> : <Icon name="refresh" size={13} />}
                  测试连接
                </button>
                <button
                  type="button"
                  className="btn btn-sm"
                  aria-busy={testingCapabilities}
                  disabled={testBusy || saving || baseUrl.trim() === ''}
                  onClick={() => void handleTestCapabilities()}
                >
                  {testingCapabilities ? (
                    <span className="spinner spinner-sm" />
                  ) : (
                    <Icon name="sparkles" size={13} />
                  )}
                  测试图像与工具
                </button>
                {testState ? (
                  <span
                    className={`settings-test-result ${testState.ok ? 'is-ok' : 'is-error'}`}
                    role="status"
                  >
                    {testState.ok ? <Icon name="check" size={13} /> : <Icon name="alert" size={13} />}
                    {testState.text}
                  </span>
                ) : null}
                {testBusy ? <span className="muted-inline">测试中…</span> : null}
              </div>
            </>
          )}
        </section>

        <section className="settings-section" aria-label="数据设置">
          <div className="settings-section-head">
            <span className="settings-title">数据</span>
          </div>
          <div className="settings-data-row">
            <span className="field-label">数据目录</span>
            <code
              title={dataRoot}
              tabIndex={0}
              aria-label="数据目录路径"
            >
              {dataRootError ? '读取失败' : dataRoot || '—'}
            </code>
            <button
              type="button"
              className="btn btn-xs settings-copy-btn"
              disabled={!dataRoot || dataRootError}
              onClick={() => void handleCopyRoot()}
            >
              {copiedRoot ? '已复制' : '复制'}
            </button>
            {onChangeDataRoot ? (
              <button
                type="button"
                className="btn btn-xs settings-copy-btn"
                disabled={changingRoot}
                onClick={() => void handleChangeRoot()}
              >
                {changingRoot ? '切换中…' : '更改'}
              </button>
            ) : null}
          </div>
          {!dataRootError && dataRoot ? (
            <DataRootScanStatus
              state={scanState}
              onRetry={retryScan}
              retryLabel="检查"
              alwaysShowRetry
              variant="settings"
              className="settings-data-scan"
            />
          ) : null}
          {dataRootProblem ? (
            <span className="settings-key-notice" role="alert">
              {dataRootProblem}
            </span>
          ) : null}
          {dataRootChangeError ? (
            <span className="settings-key-notice" role="alert">
              {dataRootChangeError}
            </span>
          ) : null}
          {dataRootSuccess ? (
            <div className="settings-data-success" role="status">
              <span>{dataRootSuccess}</span>
              <button type="button" className="btn btn-xs" onClick={onClose}>
                关闭设置并查看目录
              </button>
            </div>
          ) : null}
          <div className="dialog-hint">
            更改立即生效并自动记住；未保存的 AI 设置会保留。
          </div>
          {version ? (
            <div className="settings-data-row">
              <span className="field-label">版本</span>
              <span className="settings-version">{version}</span>
            </div>
          ) : null}
        </section>

        <section className="settings-section" aria-label="MCP 服务">
          <div className="settings-section-head">
            <span className="settings-title">MCP 服务</span>
            {onOpenMcpConfig ? (
              <button
                type="button"
                className="btn btn-xs settings-mcp-wizard-btn"
                onClick={onOpenMcpConfig}
              >
                <Icon name="settings" size={12} /> 配置向导
              </button>
            ) : null}
          </div>
          <div className="settings-data-row">
            <span className="field-label">stdio 命令</span>
            <code tabIndex={0} aria-label="MCP 启动命令">
              {mcpLoading ? '正在读取 MCP 命令…' : mcpDisplayCommand}
            </code>
            <button
              type="button"
              className="btn btn-xs settings-copy-btn"
              disabled={mcpLoading}
              onClick={() => void handleCopyMcp()}
            >
              {copiedMcp ? '已复制' : '复制'}
            </button>
          </div>
          {mcpFailed ? (
            <span className="settings-mcp-fallback-label" role="status">
              示例命令（仅源码根目录可用）
            </span>
          ) : null}
          <div className="dialog-hint">
            Claude Desktop / Cursor / VS Code 等客户端共 21 个工具；完整配置与客户端示例请使用配置向导。
          </div>
        </section>
          </div>

          {saveError ? (
            <div className="dialog-error" role="alert">
              {saveError}
            </div>
          ) : null}

          <div className="settings-footer">
            {saveDisabledReason ? (
              <div className="settings-save-reason" role="status">
                {saveDisabledReason}
              </div>
            ) : null}
            <div className="modal-actions settings-actions">
              <button type="button" className="btn" disabled={saving} onClick={onClose}>
                取消
              </button>
              <button
                type="submit"
                className="btn btn-primary"
                aria-busy={saving}
                disabled={!canSave}
              >
                {saving ? '保存中…' : '保存'}
              </button>
            </div>
          </div>
        </form>
      </Modal>
      {confirmClearKey ? (
        <ConfirmDialog
          title="清除 API Key"
          message="清除已保存的 API Key？保存后生效，取消不影响其他未保存设置。"
          confirmLabel="确认清除"
          cancelLabel="取消"
          danger
          onConfirm={confirmClearApiKey}
          onCancel={cancelClearKey}
        />
      ) : null}
    </>
  );
}
