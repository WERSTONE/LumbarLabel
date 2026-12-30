import { useEffect, useRef, useState } from 'react';
import { fetchMcpConfig, safeErrorMessage } from '../api/client';
import type { McpClientKind, McpConfigResponse } from '../api/types';
import {
  copyTextToClipboard,
  downloadTextFile,
  formatMcpCommand,
  formatMcpEnv,
  formatMcpMode,
  MCP_CLIENT_OPTIONS,
  mcpConfigFilename,
  mcpConfigJsonText,
} from '../lib/mcpConfig';
import { Icon } from './Icons';
import { Modal } from './Modal';

interface McpConfigDialogProps {
  onClose: () => void;
}

interface ConfigState {
  status: 'loading' | 'ready' | 'error';
  response?: McpConfigResponse;
  error?: string;
}

export function McpConfigDialog({ onClose }: McpConfigDialogProps) {
  const [client, setClient] = useState<McpClientKind>('claude');
  const [state, setState] = useState<ConfigState>({ status: 'loading' });
  const [nonce, setNonce] = useState(0);
  const [copied, setCopied] = useState(false);
  const [copyError, setCopyError] = useState<string | null>(null);
  const requestIdRef = useRef(0);
  const copyTimerRef = useRef<number | null>(null);

  useEffect(() => {
    const requestId = requestIdRef.current + 1;
    requestIdRef.current = requestId;
    setState({ status: 'loading' });
    setCopied(false);
    setCopyError(null);
    void fetchMcpConfig(client)
      .then((response) => {
        if (requestId !== requestIdRef.current) return;
        setState({ status: 'ready', response });
      })
      .catch((err: unknown) => {
        if (requestId !== requestIdRef.current) return;
        setState({ status: 'error', error: safeErrorMessage(err) });
      });
    return () => {
      requestIdRef.current += 1;
    };
  }, [client, nonce]);

  useEffect(() => {
    return () => {
      if (copyTimerRef.current !== null) {
        window.clearTimeout(copyTimerRef.current);
      }
    };
  }, []);

  const response = state.status === 'ready' ? state.response ?? null : null;
  const jsonText = response ? mcpConfigJsonText(response) : '';

  const handleCopy = async () => {
    if (!response) return;
    const ok = await copyTextToClipboard(jsonText);
    if (!ok) {
      setCopied(false);
      setCopyError('复制失败，请手动选择配置 JSON 复制。');
      return;
    }
    setCopyError(null);
    setCopied(true);
    if (copyTimerRef.current !== null) {
      window.clearTimeout(copyTimerRef.current);
    }
    copyTimerRef.current = window.setTimeout(() => {
      setCopied(false);
      copyTimerRef.current = null;
    }, 1600);
  };

  const handleDownload = () => {
    if (!response) return;
    downloadTextFile(mcpConfigFilename(response.client ?? client), jsonText);
  };

  return (
    <Modal
      title="MCP 配置向导"
      onClose={onClose}
      width={620}
      className="mcp-config-modal"
    >
      <div className="mcp-config-scroll">
      <div
        className="mcp-client-switch"
        role="group"
        aria-label="选择 MCP 客户端"
      >
        {MCP_CLIENT_OPTIONS.map((option) => (
          <button
            key={option.value}
            type="button"
            className={`mcp-client-btn ${
              client === option.value ? 'is-active' : ''
            }`}
            aria-pressed={client === option.value}
            onClick={() => setClient(option.value)}
          >
            {option.label}
          </button>
        ))}
      </div>

      {state.status === 'loading' ? (
        <div className="dialog-loading" role="status">
          <span className="spinner spinner-sm" /> 正在生成 MCP 配置…
        </div>
      ) : state.status === 'error' ? (
        <div className="dialog-error mcp-config-error" role="alert">
          <span>加载 MCP 配置失败：{state.error}</span>
          <button
            type="button"
            className="btn btn-xs"
            onClick={() => setNonce((value) => value + 1)}
          >
            <Icon name="refresh" size={12} /> 重试
          </button>
        </div>
      ) : response ? (
        <div className="mcp-config-content">
          <section className="mcp-config-summary" aria-label="MCP 启动配置">
            <div className="mcp-config-summary-head">
              <span
                className={`chip mcp-mode-badge ${
                  response.mode === 'bundled' ? 'is-bundled' : 'is-dev'
                }`}
              >
                {formatMcpMode(response.mode)}
              </span>
              <span className="muted-inline">
                {response.client_label || client}
              </span>
            </div>
            <div className="mcp-config-row">
              <span className="field-label">启动命令</span>
              <code className="mcp-config-command">
                {formatMcpCommand(response.command, response.args)}
              </code>
            </div>
            {formatMcpEnv(response.env).length > 0 ? (
              <div className="mcp-config-row">
                <span className="field-label">环境变量</span>
                <div className="mcp-config-env">
                  {formatMcpEnv(response.env).map((entry) => (
                    <code key={entry}>{entry}</code>
                  ))}
                </div>
              </div>
            ) : (
              <div className="dialog-hint">无需额外环境变量。</div>
            )}
            {response.warnings && response.warnings.length > 0 ? (
              <div
                className="dialog-warning mcp-config-warnings"
                role="alert"
              >
                <Icon name="alert" size={13} />
                <ul>
                  {response.warnings.map((warning, index) => (
                    <li key={`${index}-${warning}`}>{warning}</li>
                  ))}
                </ul>
              </div>
            ) : null}
          </section>

          <section className="mcp-config-json-section" aria-label="配置 JSON">
            <div className="mcp-config-json-head">
              <span className="field-label">配置 JSON</span>
              <div className="mcp-config-actions">
                <button
                  type="button"
                  className="btn btn-sm"
                  onClick={() => void handleCopy()}
                >
                  {copied ? (
                    <>
                      <Icon name="check" size={12} /> 已复制
                    </>
                  ) : (
                    '复制配置'
                  )}
                </button>
                <button
                  type="button"
                  className="btn btn-sm"
                  onClick={handleDownload}
                >
                  <Icon name="download" size={12} /> 下载配置 JSON
                </button>
              </div>
            </div>
            {copyError ? (
              <div className="dialog-error" role="alert">
                {copyError}
              </div>
            ) : null}
            <pre
              className="mcp-config-json"
              tabIndex={0}
              aria-label="MCP 配置 JSON"
            >
              <code>{jsonText}</code>
            </pre>
          </section>

          <section className="mcp-config-paths" aria-label="配置文件路径">
            <span className="field-label">配置文件路径</span>
            {response.config_paths && response.config_paths.length > 0 ? (
              <ul className="mcp-config-path-list">
                {response.config_paths.map((path) => (
                  <li key={path}>
                    <code>{path}</code>
                  </li>
                ))}
              </ul>
            ) : (
              <div className="dialog-hint">
                请在客户端的 MCP 配置中添加以上配置项。
              </div>
            )}
            <p className="dialog-hint">
              将配置片段合并到对应客户端配置中，重启客户端或重新加载 MCP
              服务并确认已启用；本向导只展示路径，不会自动修改用户目录中的配置文件。
            </p>
          </section>

          <div className="mcp-config-security">
            <Icon name="lock" size={13} />
            <span>
              仅本机 stdio 通信，不开放端口；MCP
              写入仅生成草稿，不会自动确认或覆盖已确认记录。不显示或包含任何 API
              Key。
            </span>
          </div>
        </div>
      ) : null}
      </div>

      <div className="modal-actions mcp-config-actions">
        <span className="modal-actions-spacer" />
        <button type="button" className="btn" onClick={onClose}>
          关闭
        </button>
      </div>
    </Modal>
  );
}
