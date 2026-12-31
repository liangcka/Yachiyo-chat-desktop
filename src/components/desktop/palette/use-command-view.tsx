import { useMemo } from "react";
import { recentCommands, rememberCommand, searchCommands, type CommandHit, type PaletteCommand } from "../../../features/palette/commands";
import { HighlightedText, type PaletteItem, type PaletteSection, type PaletteView } from "./view";

function commandItem({ command, positions }: CommandHit, showGroup: boolean, section = ""): PaletteItem {
  return {
    key: `${section}${command.id}`,
    run: command.unavailable !== undefined ? undefined : () => {
      if (command.transient !== true) rememberCommand(command.id);
      command.run();
    },
    content: (
      <>
        <span className="command-palette__label"><HighlightedText text={command.label} positions={positions} /></span>
        <span className="command-palette__detail">{command.unavailable ?? (showGroup ? command.group : null)}</span>
        {command.shortcut !== undefined ? <kbd className="command-palette__keys">{command.shortcut}</kbd> : null}
      </>
    ),
  };
}

export function useCommandView(active: boolean, commands: readonly PaletteCommand[], text: string, ja: boolean): PaletteView {
  return useMemo<PaletteView>(() => {
    if (!active) return { sections: [] };
    const empty = ja ? "一致する項目はありません" : "没有找到匹配内容";
    if (text !== "") return { empty, sections: [{ key: "hits", items: searchCommands(commands, text).map((hit) => commandItem(hit, true)) }] };
    const groups = new Map<string, PaletteItem[]>();
    for (const command of commands) {
      const items = groups.get(command.group) ?? [];
      items.push(commandItem({ command, positions: [] }, false));
      groups.set(command.group, items);
    }
    const recent = recentCommands().flatMap((id) => commands.find((command) => command.id === id) ?? []);
    const sections: PaletteSection[] = [...groups].map(([group, items]) => ({ key: group, heading: group, items }));
    return {
      empty,
      sections: [{ key: "recent", heading: "最近使用", items: recent.map((command) => commandItem({ command, positions: [] }, true, "recent-")) }, ...sections],
    };
  }, [active, commands, ja, text]);
}
