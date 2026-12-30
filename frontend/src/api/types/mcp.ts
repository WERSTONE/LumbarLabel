// Mainstream MCP client configuration payloads.
export type McpClientKind = 'claude' | 'cursor' | 'vscode' | 'generic';

export interface McpConfigResponse {
  client: McpClientKind;
  client_label: string;
  command: string;
  args: string[];
  env: Record<string, string>;
  config: Record<string, unknown>;
  config_json: string;
  config_paths: string[];
  mode: 'bundled' | 'dev';
  packaged_available: boolean;
  warnings: string[];
}
