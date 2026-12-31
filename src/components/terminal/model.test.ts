import { describe, expect, it } from "vitest";
import { terminalShortcut, referenceText, removeTab, tabTitle } from "./model";

describe("终端交互", () => {
  it("终端独占组合键，仅让出面板开关", () => {
    for (const key of ["k", "n", "b", "[", "j", "1", "2", ",", "Escape"]) {
      expect(terminalShortcut(new KeyboardEvent("keydown", { key, ctrlKey: true }), true, true)).toBe("shell");
    }
    expect(terminalShortcut(new KeyboardEvent("keydown", { key: "j", ctrlKey: true }), false, true)).toBe("toggle");
    expect(terminalShortcut(new KeyboardEvent("keydown", { key: "j" }), false, true)).toBe("app");
  });

  it("终端开着而焦点在别处时先聚焦，再按才收起", () => {
    const press = new KeyboardEvent("keydown", { code: "Backquote", ctrlKey: true });
    expect(terminalShortcut(press, false, false)).toBe("toggle");
    expect(terminalShortcut(press, false, true)).toBe("focus");
    expect(terminalShortcut(press, true, true)).toBe("toggle");
  });

  it("引用注明来源，保留尾部并防止嵌套围栏提前结束", () => {
    const result = referenceText("cmd", "头".repeat(20000) + "\n```\n末尾", false);
    expect(result).toContain("cmd");
    expect(result).toContain("已截断");
    expect(result).toContain("\n````text\n");
    expect(result).toContain("\n```\n末尾\n````");
    expect(result.length).toBeLessThan(10000);
  });

  it("标签不显示 Shell 程序的路径，正在运行的命令照常显示", () => {
    expect(tabTitle("C:\\Windows\\System32\\WindowsPowerShell\\v1.0\\powershell.exe")).toBe("");
    expect(tabTitle("管理员:  C:\\Windows\\system32\\cmd.exe")).toBe("");
    expect(tabTitle("C:\\Windows\\system32\\cmd.exe - npm  run dev")).toBe("npm  run dev");
    expect(tabTitle("MINGW64:/d/web/app")).toBe("MINGW64:/d/web/app");
    expect(tabTitle("vim: C:\\notes.txt")).toBe("vim: C:\\notes.txt");
  });

  it("关闭当前标签后优先选择右邻，关闭后台标签不抢焦点", () => {
    const tabs = [{ id: 1 }, { id: 2 }, { id: 3 }];
    expect(removeTab(tabs, 2, 2)).toEqual({ tabs: [tabs[0], tabs[2]], active: 3 });
    expect(removeTab(tabs, 1, 2).active).toBe(1);
    expect(removeTab([{ id: 1 }], 1, 1).active).toBeNull();
  });
});
