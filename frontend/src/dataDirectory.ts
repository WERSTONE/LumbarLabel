import { isTauriRuntime } from './env';

export async function pickDataDirectory(current?: string | null): Promise<string | null> {
  if (isTauriRuntime()) {
    const { open } = await import('@tauri-apps/plugin-dialog');
    const selected = await open({
      directory: true,
      multiple: false,
      title: '选择数据目录',
      defaultPath: current || undefined,
    });
    if (Array.isArray(selected)) return selected[0] ?? null;
    return typeof selected === 'string' ? selected : null;
  }
  if (typeof window === 'undefined' || typeof window.prompt !== 'function') return null;
  const entered = window.prompt('输入数据目录路径', current || '');
  return entered && entered.trim() ? entered.trim() : null;
}
