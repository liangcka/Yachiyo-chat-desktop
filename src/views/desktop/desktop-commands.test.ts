import { describe, expect, it, vi } from "vitest";
import { searchCommands } from "../../features/palette/commands";
import { desktopCommands, type DesktopCommandActions, type DesktopCommandState } from "./desktop-commands";

const state: DesktopCommandState = {
  ja: false,
  desktop: true,
  project: "D:/work/alpha",
  recentProjects: ["D:/work/alpha", "D:/work/beta"],
  running: false,
  executionMode: "confirm",
  dark: true,
  activeModel: "m1",
  models: [{ id: "m1", label: "模型一" }, { id: "m2", label: "模型二" }],
  conversations: [{ id: "c1", title: "修正排序" }],
};
const actions = new Proxy({} as Record<string, ReturnType<typeof vi.fn>>, {
  get: (target, name: string) => (target[name] ??= vi.fn()),
}) as unknown as DesktopCommandActions;
const byId = (over: Partial<DesktopCommandState> = {}) => new Map(desktopCommands({ ...state, ...over }, actions).map((command) => [command.id, command]));

describe("命令清单", () => {
  it("标识不重复，且中文与日文下都有名称", () => {
    for (const ja of [false, true]) {
      const list = desktopCommands({ ...state, ja }, actions);
      expect(new Set(list.map((command) => command.id)).size).toBe(list.length);
      expect(list.every((command) => command.label !== "" && command.group !== "")).toBe(true);
    }
  });

  it("现在不能执行的命令写明原因", () => {
    const commands = byId();
    expect(commands.get("stop")?.unavailable).toBe("没有正在运行的任务");
    expect(commands.get("reload-file")?.unavailable).toBe("没有打开的文件");
    expect(commands.get("mode-confirm")?.unavailable).toBe("正在使用");
    expect(commands.get("project-D:/work/alpha")?.unavailable).toBe("当前项目");
    expect(commands.get("model-m1")?.unavailable).toBe("正在使用");
    const running = byId({ running: true, currentFile: "a.ts" });
    expect(running.get("stop")?.unavailable).toBeUndefined();
    expect(running.get("reload-file")?.unavailable).toBeUndefined();
  });

  it("浏览器版不列出需要本地项目的命令", () => {
    const commands = byId({ desktop: false });
    expect(commands.has("new-chat")).toBe(true);
    expect(["open-file", "search-content", "toggle-terminal", "mode-readonly", "project-D:/work/beta"].filter((id) => commands.has(id))).toEqual([]);
  });

  it("执行对应的动作", () => {
    const commands = byId();
    commands.get("project-D:/work/beta")?.run();
    expect(actions.openProject).toHaveBeenCalledWith("D:/work/beta");
    commands.get("mode-full_auto")?.run();
    expect(actions.setExecutionMode).toHaveBeenCalledWith("full_auto");
    commands.get("search-content")?.run();
    expect(actions.openPalette).toHaveBeenCalledWith("%");
  });

  it("可以用中文、日文或英文找到同一条命令", () => {
    const find = (query: string) => searchCommands(desktopCommands(state, actions), query)[0]?.command.id;
    expect(find("全文検索")).toBe("search-content");
    expect(find("grep")).toBe("search-content");
    expect(find("新建终端")).toBe("new-terminal");
    expect(find("dark light")).toBe("toggle-theme");
  });
});
