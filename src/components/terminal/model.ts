import { fencedCode } from "../../domain/markdown-code";

/** 终端已打开而焦点在别处时，反引号组合键只把焦点交给终端，再按一次才收起。 */
export function terminalShortcut(event: KeyboardEvent, inside: boolean, open: boolean): "toggle" | "focus" | "shell" | "app" {
  if (event.ctrlKey && !event.shiftKey && !event.metaKey && !event.altKey && !event.isComposing) {
    if (event.code === "Backquote" || event.key === "`") return open && !inside ? "focus" : "toggle";
    if (!inside && event.key.toLowerCase() === "j") return "toggle";
  }
  return inside ? "shell" : "app";
}

export function removeTab<T extends { id: number }>(tabs: T[], active: number | null, id: number) {
  const index = tabs.findIndex((item) => item.id === id);
  const next = tabs.filter((item) => item.id !== id);
  return { tabs: next, active: active === id ? (next[index] ?? next[index - 1])?.id ?? null : active };
}

/** Windows 用程序的完整路径作初始标题，cmd 会在后面接上正在运行的命令。标签上只留命令，没有命令时显示 Shell 的名字 */
export function tabTitle(title: string): string {
  return title.replace(/^(?:[^:\\]+:\s+)?[a-z]:\\.*?\.exe(?:\s+-\s+)?/iu, "").trim();
}

export function referenceText(name: string, text: string, ja: boolean): string {
  const truncated = text.length > 8000;
  const tail = text.slice(-8000).replace(/^[\udc00-\udfff]/, "");
  const note = truncated ? (ja ? "（先頭を省略）" : "（已截断，仅保留末尾）") : "";
  const title = name.replace(/[\r\n`]/g, " ").slice(0, 100);
  return `${ja ? "ターミナル" : "终端"}「${title}」${note}\n${fencedCode(tail, "text")}\n`;
}
