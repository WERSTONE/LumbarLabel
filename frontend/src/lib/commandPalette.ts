export interface CommandEntry {
  id: string;
  group: string;
  label: string;
  hint?: string;
  keywords?: string;
}

export interface CommandGroup<T extends CommandEntry = CommandEntry> {
  group: string;
  items: T[];
}

export const MAX_VISIBLE_COMMANDS = 80;

export function filterCommands<T extends CommandEntry>(
  actions: T[],
  query: string,
): T[] {
  const tokens = query
    .trim()
    .toLowerCase()
    .split(/\s+/)
    .filter(Boolean);
  if (tokens.length === 0) return actions;
  const phrase = tokens.join(' ');
  return actions
    .map((action, index) => {
      const label = action.label.toLowerCase();
      const group = action.group.toLowerCase();
      const hint = (action.hint ?? '').toLowerCase();
      const keywords = (action.keywords ?? '').toLowerCase();
      const haystack = [label, group, hint, keywords].join('\n');
      if (!tokens.every((token) => haystack.includes(token))) return null;
      let score = 0;
      if (label === phrase) score += 1000;
      else if (label.startsWith(phrase)) score += 800;
      else if (tokens.every((token) => label.includes(token))) score += 600;
      else if (tokens.some((token) => label.includes(token))) score += 400;
      else score += 200;
      if (tokens.every((token) => keywords.includes(token))) score += 60;
      if (group.includes(phrase)) score += 30;
      return { action, index, score };
    })
    .filter(
      (entry): entry is { action: T; index: number; score: number } =>
        entry !== null,
    )
    .sort((left, right) => right.score - left.score || left.index - right.index)
    .map((entry) => entry.action);
}

export function groupCommands<T extends CommandEntry>(
  actions: T[],
): CommandGroup<T>[] {
  const order: string[] = [];
  const byGroup = new Map<string, T[]>();
  for (const action of actions) {
    let items = byGroup.get(action.group);
    if (!items) {
      items = [];
      byGroup.set(action.group, items);
      order.push(action.group);
    }
    items.push(action);
  }
  return order.map((group) => ({ group, items: byGroup.get(group) ?? [] }));
}
