import { beforeEach, describe, expect, it, vi } from "vitest";
import { recentCommands, rememberCommand, searchCommands, type PaletteCommand } from "./commands";

const command = (id: string, label: string, keywords?: string): PaletteCommand => ({ id, label, group: "命令", keywords, run: vi.fn() });
const commands = [
  command("terminal", "打开或收起终端", "toggle terminal shell"),
  command("search", "搜索项目内容", "find in files grep 全局搜索"),
  command("settings", "联网搜索", "web search"),
  command("theme", "切换到浅色主题", "theme dark light"),
];
const find = (query: string) => searchCommands(commands, query).map((hit) => hit.command.id);

describe("查找命令", () => {
  it("名称命中的排在检索词命中的前面，并给出名称里的命中位置", () => {
    expect(find("搜索")).toEqual(["search", "settings"]);
    expect(searchCommands(commands, "终端")[0]).toMatchObject({ command: { id: "terminal" }, positions: [5, 6] });
  });

  it("可以用英文检索词查找，此时名称里没有高亮", () => {
    expect(find("terminal")).toEqual(["terminal"]);
    expect(searchCommands(commands, "grep")[0]).toMatchObject({ command: { id: "search" }, positions: [] });
  });

  it("字符只是零散凑巧出现的不算命中", () => {
    expect(find("lmh")).toEqual([]);
    expect(find("没有这个命令")).toEqual([]);
  });
});

describe("最近使用的命令", () => {
  beforeEach(() => localStorage.clear());

  it("去重、最新在前且有上限，坏数据按空处理", () => {
    for (const id of ["a", "b", "a", "c"]) rememberCommand(id);
    expect(recentCommands()).toEqual(["c", "a", "b"]);
    for (let index = 0; index < 9; index += 1) rememberCommand(String(index));
    expect(recentCommands()).toHaveLength(6);
    localStorage.setItem("yachiyo-recent-commands", "[1,");
    expect(recentCommands()).toEqual([]);
  });
});
