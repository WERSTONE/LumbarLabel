export function backupIssueKindLabel(kind: string): string {
  if (kind === 'invalid_json') return 'JSON 损坏/无法解析';
  if (kind === 'quarantined') return '已隔离文件 .corrupt-*';
  return kind || '未知问题';
}

export function formatBackupTime(value: string | null | undefined): string {
  if (!value) return '—';
  const date = new Date(value);
  if (Number.isNaN(date.getTime())) return value;
  return date.toLocaleString('zh-CN', {
    year: 'numeric',
    month: '2-digit',
    day: '2-digit',
    hour: '2-digit',
    minute: '2-digit',
    hour12: false,
  });
}

export function formatBackupSize(bytes: number): string {
  if (!Number.isFinite(bytes) || bytes < 0) return '—';
  return `${(bytes / 1024).toFixed(1)} KB`;
}

/**
 * The API may expose `last_backup` as a backup name (current backend) or as an
 * ISO timestamp. Prefer the matching backup's created_at so the UI always
 * shows a readable time.
 */
export function formatLastBackupLabel(
  lastBackup: string | null | undefined,
  backups: Array<{ name: string; created_at: string }>,
): string | null {
  if (!lastBackup) return null;
  const matched = backups.find((backup) => backup.name === lastBackup);
  if (matched) return formatBackupTime(matched.created_at);
  const parsed = new Date(lastBackup);
  if (!Number.isNaN(parsed.getTime())) return formatBackupTime(lastBackup);
  const nameMatch = /^backup-(\d{4})(\d{2})(\d{2})-(\d{2})(\d{2})(\d{2})/.exec(lastBackup);
  if (nameMatch) {
    const date = new Date(
      Number(nameMatch[1]),
      Number(nameMatch[2]) - 1,
      Number(nameMatch[3]),
      Number(nameMatch[4]),
      Number(nameMatch[5]),
      Number(nameMatch[6]),
    );
    if (!Number.isNaN(date.getTime())) return formatBackupTime(date.toISOString());
  }
  return lastBackup;
}
