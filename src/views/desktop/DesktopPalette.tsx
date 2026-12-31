import { CommandPalette, type CommandPaletteProps } from "../../components/desktop/CommandPalette";
import { desktopCommands, type DesktopCommandActions, type DesktopCommandState } from "./desktop-commands";

interface DesktopPaletteProps extends Omit<CommandPaletteProps, "commands"> {
  state: DesktopCommandState;
  actions: DesktopCommandActions;
}

/** 命令清单在这里生成，面板没打开时布局不必为它计算 */
export function DesktopPalette({ state, actions, ...palette }: DesktopPaletteProps) {
  return <CommandPalette {...palette} commands={desktopCommands(state, actions)} />;
}
