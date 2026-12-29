import { useEffect, useState, type FormEvent } from 'react';
import { fetchHealth, errorMessage } from '../api/client';
import type {
  AgentCapabilityTestResult,
  AgentConfig,
  AgentConfigUpdate,
  AgentTestResult,
} from '../api/types';
import { Dropdown } from './Dropdown';
import { Icon } from './Icons';
import { Modal } from './Modal';

interface SettingsDialogProps {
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
  config,
  configLoading,
  configError,
  onClose,
  onRetryConfig,
  onSave,
  onTest,
  onTestCapabilities,
}: SettingsDialogProps) {
  const [initialized, setInitialized] = useState(false);
  const [enabled, setEnabled] = useState(false);
  const [preset, setPreset] = useState<ProviderPreset>('custom');
  const [baseUrl, setBaseUrl] = useState('');
  const [model, setModel] = useState('');
  const [apiKey, setApiKey] = useState('');
  const [clearKey, setClearKey] = useState(false);
  const [maxSteps, setMaxSteps] = useState('12');
  const [saving, setSaving] = useState(false);
  const [testing, setTesting] = useState(false);
  const [testingCapabilities, setTestingCapabilities] = useState(false);
  const [testState, setTestState] = useState<TestState | null>(null);
  const [saveError, setSaveError] = useState<string | null>(null);
  const [dataRoot, setDataRoot] = useState<string>('');
  const [version, setVersion] = useState<string>('');
  const [dataRootError, setDataRootError] = useState(false);

  useEffect(() => {
    if (config && !initialized) {
      setEnabled(config.enabled);
      setPreset(detectPreset(config.base_url));
      setBaseUrl(config.base_url);
      setModel(config.model);
      setMaxSteps(String(config.max_steps));
      setInitialized(true);
    }
  }, [config, initialized]);

  useEffect(() => {
    setTestState(null);
    setSaveError(null);
  }, [baseUrl, model, apiKey]);

  useEffect(() => {
    let cancelled = false;
    void fetchHealth()
      .then((health) => {
        if (cancelled) return;
        setDataRoot(health.data_root ?? '');
        setVersion(health.version ?? '');
        setDataRootError(false);
      })
      .catch(() => {
        if (!cancelled) setDataRootError(true);
      });
    return () => {
      cancelled = true;
    };
  }, []);

  const testBusy = testing || testingCapabilities;
  const envKey = config?.key_source === 'env';
  const fileKey = config?.key_source === 'file' && config?.has_api_key;
  const keyPlaceholder = envKey
    ? '由环境变量提供'
    : clearKey
      ? '保存后清除已保存的 Key'
      : fileKey
        ? '已保存，留空保持不变'
        : '可选（本地端点可留空）';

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
      setBaseUrl(item.baseUrl);
      setModel(item.model);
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

  const canSave =
    initialized &&
    !saving &&
    !testBusy &&
    (!enabled || (baseUrl.trim() !== '' && model.trim() !== ''));

  return (
    <Modal title="设置" onClose={onClose} width={500} closeDisabled={saving || testBusy}>
      <form className="settings-form" onSubmit={handleSave}>
        <section className="settings-section" aria-label="助手设置">
          <div className="settings-section-head">
            <span className="settings-title">助手</span>
            <button
              type="button"
              role="switch"
              aria-checked={enabled}
              aria-label="启用助手"
              className={`settings-switch ${enabled ? 'is-on' : ''}`}
              disabled={!initialized || saving || testBusy}
              onClick={() => setEnabled((value) => !value)}
            >
              <span className="settings-switch-thumb" />
            </button>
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
                  onChange={(event) => setBaseUrl(event.target.value)}
                />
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
                    onChange={(event) => setModel(event.target.value)}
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
                  {fileKey && !clearKey ? (
                    <button
                      type="button"
                      className="link-btn settings-clear-key"
                      disabled={saving || testBusy}
                      onClick={() => {
                        setApiKey('');
                        setClearKey(true);
                        setTestState(null);
                      }}
                    >
                      清除
                    </button>
                  ) : null}
                </div>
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
                    if (event.target.value) setClearKey(false);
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
              </div>
            </>
          )}
        </section>

        <section className="settings-section" aria-label="数据设置">
          <span className="settings-title">数据</span>
          <div className="settings-data-row">
            <span className="field-label">数据目录</span>
            <code title={dataRoot}>
              {dataRootError ? '读取失败' : dataRoot || '—'}
            </code>
          </div>
          {version ? (
            <div className="settings-data-row">
              <span className="field-label">版本</span>
              <span className="settings-version">{version}</span>
            </div>
          ) : null}
        </section>

        {saveError ? (
          <div className="dialog-error" role="alert">
            {saveError}
          </div>
        ) : null}

        <div className="modal-actions settings-actions">
          <button type="button" className="btn" disabled={saving || testBusy} onClick={onClose}>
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
