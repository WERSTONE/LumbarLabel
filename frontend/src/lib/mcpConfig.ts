import type { McpClientKind, McpConfigResponse } from '../api/types';

export const MCP_CLIENT_OPTIONS: Array<{
  value: McpClientKind;
  label: string;
}> = [
  { value: 'claude', label: 'Claude Desktop' },
  { value: 'cursor', label: 'Cursor' },
  { value: 'vscode', label: 'VS Code' },
  { value: 'generic', label: '通用 JSON' },
];

export function mcpConfigFilename(client: McpClientKind): string {
  return `lumbarlabel-mcp-${client}.json`;
}

export function formatMcpMode(mode: McpConfigResponse['mode']): string {
  return mode === 'bundled' ? '已打包 · lumbarlabel-mcp' : '开发环境 · lumbarlabel-mcp';
}

function quoteArg(value: string): string {
  return /[\s"]/u.test(value) ? `"${value.replace(/"/g, '\\"')}"` : value;
}

export function formatMcpCommand(command: string, args: string[]): string {
  return [command, ...(args ?? [])]
    .filter((part) => typeof part === 'string' && part.trim() !== '')
    .map(quoteArg)
    .join(' ');
}

export function mcpConfigJsonText(response: McpConfigResponse): string {
  if (response.config_json && response.config_json.trim() !== '') {
    return response.config_json;
  }
  return JSON.stringify(response.config ?? {}, null, 2);
}

export function formatMcpEnv(env: Record<string, string> | null | undefined): string[] {
  if (!env) return [];
  return Object.entries(env)
    .filter(([key, value]) => Boolean(key) && typeof value === 'string')
    .map(([key, value]) => `${key}=${value}`);
}

export async function copyTextToClipboard(text: string): Promise<boolean> {
  try {
    if (
      typeof navigator !== 'undefined' &&
      navigator.clipboard &&
      typeof navigator.clipboard.writeText === 'function'
    ) {
      await navigator.clipboard.writeText(text);
      return true;
    }
  } catch {
    // Fall through to the textarea fallback.
  }
  try {
    const textarea = document.createElement('textarea');
    textarea.value = text;
    textarea.style.position = 'fixed';
    textarea.style.opacity = '0';
    document.body.appendChild(textarea);
    textarea.select();
    const ok =
      typeof document.execCommand === 'function'
        ? document.execCommand('copy')
        : false;
    textarea.remove();
    return ok;
  } catch {
    return false;
  }
}

export function downloadTextFile(
  filename: string,
  text: string,
  mime = 'application/json',
): void {
  const blob = new Blob([text], { type: mime });
  let url = '';
  let revoke = false;
  if (typeof URL !== 'undefined' && typeof URL.createObjectURL === 'function') {
    url = URL.createObjectURL(blob);
    revoke = true;
  } else {
    url = `data:${mime};charset=utf-8,${encodeURIComponent(text)}`;
  }
  const anchor = document.createElement('a');
  anchor.href = url;
  anchor.download = filename;
  anchor.style.display = 'none';
  document.body.appendChild(anchor);
  anchor.click();
  anchor.remove();
  if (revoke && typeof URL.revokeObjectURL === 'function') {
    const revokeObjectURL = URL.revokeObjectURL;
    window.setTimeout(() => {
      if (typeof revokeObjectURL === 'function') {
        revokeObjectURL.call(URL, url);
      }
    }, 1000);
  }
}
