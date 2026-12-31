export type PaletteMode = "file" | "command" | "content" | "line";

export interface PaletteQuery {
  mode: PaletteMode;
  /** 去掉前缀与行号后的查询 */
  text: string;
  line?: number;
  column?: number;
}

export const MODE_PREFIX: Record<PaletteMode, string> = { file: "", command: ">", content: "%", line: ":" };

/** 中文输入法下打出的全角符号同样有效 */
const PREFIXES: Record<string, PaletteMode> = { ">": "command", "》": "command", "＞": "command", "%": "content", "％": "content", ":": "line", "：": "line" };

function position(line: string | undefined, column: string | undefined): Pick<PaletteQuery, "line" | "column"> {
  return {
    ...(line ? { line: Math.max(1, Number(line)) } : {}),
    ...(column ? { column: Math.max(1, Number(column)) } : {}),
  };
}

/** 解析输入：前缀决定模式；文件名后可以带“:行”或“:行:列” */
export function parsePaletteQuery(raw: string): PaletteQuery {
  const mode = PREFIXES[raw.charAt(0)] ?? "file";
  const rest = mode === "file" ? raw : raw.slice(1);
  if (mode === "content") return { mode, text: rest };
  if (mode === "command") return { mode, text: rest.trim() };
  if (mode === "line") {
    const match = /^\s*(\d*)(?:[:：,，](\d*))?/u.exec(rest);
    return { mode, text: "", ...position(match?.[1], match?.[2]) };
  }
  const match = /^(.*?)[:：](\d*)(?:[:：](\d*))?$/u.exec(rest.trim());
  if (match === null || match[1] === "") return { mode, text: rest.trim() };
  return { mode, text: match[1], ...position(match[2], match[3]) };
}
