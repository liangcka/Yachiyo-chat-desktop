import { fuzzyMatch } from "./fuzzy";

export interface PaletteCommand {
  id: string;
  label: string;
  group: string;
  /** 补充的检索词，写上中日英的常用说法 */
  keywords?: string;
  shortcut?: string;
  /** 现在不能执行的原因；有值时置灰并显示 */
  unavailable?: string;
  /** 不记入“最近使用” */
  transient?: boolean;
  run: () => void;
}

export interface CommandHit {
  command: PaletteCommand;
  /** 命中的字符在 label 中的下标 */
  positions: readonly number[];
}

/** 每个字符平均低于这个分数时视为凑巧命中：字符散落在很长的检索词里 */
const MINIMUM_SCORE = 15;

/** 按名称、分组与检索词查找，名称命中的优先，其余保持原有顺序 */
export function searchCommands(commands: readonly PaletteCommand[], query: string): CommandHit[] {
  const length = query.replace(/\s/gu, "").length;
  const ranked: { hit: CommandHit; score: number }[] = [];
  for (const command of commands) {
    const prefix = `${command.group} ${command.keywords ?? ""} `;
    const text = prefix + command.label;
    const match = fuzzyMatch(text, query, undefined, prefix.length);
    if (match === undefined || match.score < length * MINIMUM_SCORE) continue;
    const positions = match.positions.filter((position) => position >= prefix.length).map((position) => position - prefix.length);
    ranked.push({ hit: { command, positions }, score: match.score + (positions.length === match.positions.length ? 40 : 0) });
  }
  return ranked.sort((a, b) => b.score - a.score).map((entry) => entry.hit);
}

const STORAGE_RECENT_COMMANDS = "yachiyo-recent-commands";
const RECENT_COMMANDS = 6;

export function recentCommands(): string[] {
  try {
    const parsed: unknown = JSON.parse(localStorage.getItem(STORAGE_RECENT_COMMANDS) ?? "[]");
    return Array.isArray(parsed) ? parsed.filter((id): id is string => typeof id === "string") : [];
  } catch {
    return [];
  }
}

export function rememberCommand(id: string): void {
  try {
    localStorage.setItem(STORAGE_RECENT_COMMANDS, JSON.stringify([id, ...recentCommands().filter((entry) => entry !== id)].slice(0, RECENT_COMMANDS)));
  } catch {
    /* 存储受限时不记录 */
  }
}
