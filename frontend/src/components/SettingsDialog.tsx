import { useEffect, useRef, useState, type FormEvent } from 'react';
import { fetchHealth, errorMessage } from '../api/client';
import { pickDataDirectory } from '../dataDirectory';
import type {
  AgentCapabilityTestResult,
  AgentConfig,
  AgentConfigUpdate,
  AgentTestResult,
} from '../api/types';
import { useDataRootScan } from '../hooks/useDataRootScan';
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
  const [initialized, setInitialized] = useState(false);
  const [enabled, setEnabled] = useState(false);
  const [preset, setPreset] = useState<ProviderPreset>('custom');
  const [baseUrl, setBaseUrl] = useState('');
  const [model, setModel] = useState('');
  const [apiKey, setApiKey] = useState('');
  const [clearKey, setClearKey] = useState(false);
  const [confirmClearKey, setConfirmClearKey] = useState(false);
  const [keyNotice, setKeyNotice] = useState<string | null>(null);
  const [maxSteps, setMaxSteps] = useState('12');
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
  const [changingRoot, setChangingRoot] = useState(false);
  const [copiedRoot, setCopiedRoot] = useState(false);
  const [copiedMcp, setCopiedMcp] = useState(false);
  const customValuesRef = useRef<{ baseUrl: string; model: string } | null>(null);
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
      if (detected === 'custom') {
        customValuesRef.current = {
          baseUrl: config.base_url,
          model: config.model,
        };
      }
      setInitialized(true);
    }
  }, [config, initialized]);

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
          ? '服务地址已变更，请重新输入 Key（留空将清除旧 Key）'
          : '已保存，留空保持不变'
        : '可选（本地服务可留空）';

  const changeBaseUrl = (nextBase: string, syncCustom = true) => {
    const previous = normalizeBase(baseUrl);
    const next = normalizeBase(nextBase);
    setBaseUrl(nextBase);
    if (previous !== next) {
      setApiKey('');
      setClearKey(false);
      setConfirmClearKey(false);
      if (config && next !== normalizeBase(config.base_url)) {
        setKeyNotice(
          'Base URL 已变更，请重新输入 API Key；旧 Key 不会发送到新服务地址，留空保存将清除已保存的 Key。',
        );
      } else {
        setKeyNotice(null);
      }
    }
    if (syncCustom && preset === 'custom') {
      customValuesRef.current = { baseUrl: nextBase, model };
    }
  };

  const handleSave = async (event: FormEvent) => {
    event.preventDefault();
    if (saving || testBusy) return;
    setSaving(true);
    setSaveError(null);
    try {
      const update: AgentConfigUpdate = {
        enabled,
        base_url: baseUrl.trim(),
        model: model.trim(),
        max_steps: Number(maxSteps) || 12,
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
      changeBaseUrl(item.baseUrl, false);
      setModel(item.model);
    } else if (customValuesRef.current) {
      const custom = customValuesRef.current;
      changeBaseUrl(custom.baseUrl, true);
      setModel(custom.model);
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
    try {
      if (navigator.clipboard?.writeText) {
        await navigator.clipboard.writeText(dataRoot);
      } else {
        const input = document.createElement('textarea');
        input.value = dataRoot;
        input.style.position = 'fixed';
        input.style.opacity = '0';
        document.body.appendChild(input);
        input.select();
        document.execCommand('copy');
        input.remove();
      }
      setCopiedRoot(true);
      window.setTimeout(() => setCopiedRoot(false), 1600);
    } catch {
      setCopiedRoot(false);
    }
  };

  const handleCopyMcp = async () => {
    try {
      const command = 'python -m lumbarlabel.mcp_server';
      if (navigator.clipboard?.writeText) {
        await navigator.clipboard.writeText(command);
      } else {
        const input = document.createElement('textarea');
        input.value = command;
        input.style.position = 'fixed';
        input.style.opacity = '0';
        document.body.appendChild(input);
        input.select();
        document.execCommand('copy');
        input.remove();
      }
      setCopiedMcp(true);
      window.setTimeout(() => setCopiedMcp(false), 1600);
    } catch {
      setCopiedMcp(false);
    }
  };

  const handleChangeRoot = async () => {
    if (!onChangeDataRoot || changingRoot) return;
    const selected = await pickDataDirectory(dataRoot);
    if (!selected) return;
    if (selected === dataRoot) {
      setDataRootChangeError('当前已是该数据目录');
      return;
    }
    setChangingRoot(true);
    setDataRootChangeError(null);
    try {
      await onChangeDataRoot(selected);
    } catch (error) {
      setDataRootChangeError(errorMessage(error));
    } finally {
      setChangingRoot(false);
    }
  };

  const canSave =
    initialized &&
    !saving &&
    !changingRoot &&
    !testBusy &&
    (!enabled || (baseUrl.trim() !== '' && model.trim() !== ''));

  return (
    <Modal title="设置" onClose={onClose} width={520} closeDisabled={saving}>
      <form className="settings-form" onSubmit={handleSave}>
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
                  id="settings-base-url"
                  className="text-input"
                  type="url"
                  value={baseUrl}
                  spellCheck={false}
                  placeholder="https://api.openai.com/v1"
                  disabled={saving || testBusy}
                  data-autofocus
                  onChange={(event) => changeBaseUrl(event.target.value)}
                />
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
                    onChange={(event) => {
                      setModel(event.target.value);
                      if (preset === 'custom') {
                        customValuesRef.current = {
                          baseUrl,
                          model: event.target.value,
                        };
                      }
                    }}
                  />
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
                    value={maxSteps}
                    disabled={saving || testBusy}
                    onChange={(event) => setMaxSteps(event.target.value)}
                  />
                </div>
              </div>

              <div className="field">
                <div className="settings-field-head">
                  <label className="field-label" htmlFor="settings-api-key">
                    API Key
                  </label>
                  {fileKey && !clearKey && !confirmClearKey ? (
                    <button
                      type="button"
                      className="link-btn settings-clear-key"
                      disabled={saving || testBusy}
                      onClick={() => setConfirmClearKey(true)}
                    >
                      清除
                    </button>
                  ) : null}
                </div>
                {confirmClearKey ? (
                  <div className="settings-clear-confirm" role="alertdialog" aria-label="确认清除 API Key">
                    <span>清除已保存的 API Key？</span>
                    <button
                      type="button"
                      className="btn btn-xs btn-danger"
                      disabled={saving || testBusy}
                      onClick={() => {
                        setApiKey('');
                        setClearKey(true);
                        setConfirmClearKey(false);
                        setTestState(null);
                        setKeyNotice('保存后将清除已保存的 API Key。');
                      }}
                    >
                      确认清除
                    </button>
                    <button
                      type="button"
                      className="btn btn-xs"
                      disabled={saving || testBusy}
                      onClick={() => setConfirmClearKey(false)}
                    >
                      取消
                    </button>
                  </div>
                ) : null}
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
                  disabled={testBusy || saving || baseUrl.trim() === ''}
                  onClick={() => void handleTest()}
                >
                  {testing ? <span className="spinner spinner-sm" /> : <Icon name="refresh" size={13} />}
                  测试连接
                </button>
                <button
                  type="button"
                  className="btn btn-sm"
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
                {testBusy ? <span className="muted-inline">测试中…可关闭窗口取消查看</span> : null}
              </div>
            </>
          )}
        </section>

        <section className="settings-section" aria-label="数据设置">
          <span className="settings-title">数据</span>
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
          <div className="dialog-hint">
            更改数据目录立即生效并自动记住；当前未保存的 AI 设置不会丢失。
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
              python -m lumbarlabel.mcp_server
            </code>
            <button
              type="button"
              className="btn btn-xs settings-copy-btn"
              onClick={() => void handleCopyMcp()}
            >
              {copiedMcp ? '已复制' : '复制'}
            </button>
          </div>
          <div className="dialog-hint">
            MCP 面向外部客户端（Claude Desktop / Cursor / VS Code 等），共 21 个工具；可复制配置片段使用，详见配置向导或 docs/mcp.md。
          </div>
        </section>

        {saveError ? (
          <div className="dialog-error" role="alert">
            {saveError}
          </div>
        ) : null}

        <div className="modal-actions settings-actions">
          <button type="button" className="btn" disabled={saving} onClick={onClose}>
            取消
          </button>
          <button type="submit" className="btn btn-primary" disabled={!canSave}>
            {saving ? '保存中…' : '保存'}
          </button>
        </div>
      </form>
    </Modal>
  );
}
