import { beforeEach, describe, expect, it, vi } from "vitest";
import { listWorkspaceFiles } from "../../services/desktop-bridge";
import { cachedFileIndex, indexFiles, loadFileIndex, recentFiles, rememberFile, searchFiles } from "./file-index";

vi.mock("../../services/desktop-bridge", () => ({ listWorkspaceFiles: vi.fn() }));

const paths = [
  "docs/app-guide.md",
  "src/App.tsx",
  "src/app/use-chat-controller.ts",
  "src/app/use-theme.ts",
  "src/components/desktop/CommandPalette.test.tsx",
  "src/components/desktop/CommandPalette.tsx",
  "src/views/mobile/App.css",
];
const find = (query: string, limit = 10) => searchFiles(indexFiles(paths), query, limit).map((hit) => hit.path);

describe("按名字查找文件", () => {
  it("文件名完全相符的排在最前，其次是以查询开头、路径更短的", () => {
    expect(find("app.tsx")[0]).toBe("src/App.tsx");
    expect(find("app").slice(0, 2)).toEqual(["src/App.tsx", "src/views/mobile/App.css"]);
    expect(find("commandpalette")[0]).toBe("src/components/desktop/CommandPalette.tsx");
  });

  it("可以用缩写、目录加文件名、反斜杠路径查找", () => {
    expect(find("cp.tsx")[0]).toBe("src/components/desktop/CommandPalette.tsx");
    expect(find("mobile app")).toEqual(["src/views/mobile/App.css"]);
    expect(find(".\\src\\app\\use-t")[0]).toBe("src/app/use-theme.ts");
    expect(find("nothing-here")).toEqual([]);
  });

  it("空查询按顺序返回前几个，数量受限", () => {
    expect(find("", 2)).toHaveLength(2);
  });

  it("两万个文件的筛选足够快，输入不会卡顿", () => {
    const many = indexFiles(Array.from({ length: 20_000 }, (_, index) => `packages/module-${index % 97}/src/features/component-${index}/ComponentView${index}.tsx`));
    const started = performance.now();
    expect(searchFiles(many, "compview19", 50)).toHaveLength(50);
    expect(performance.now() - started).toBeLessThan(1500);
  });
});

describe("文件清单与最近记录", () => {
  beforeEach(() => localStorage.clear());

  it("清单按项目缓存；读取失败时保留上一次的", async () => {
    vi.mocked(listWorkspaceFiles).mockResolvedValueOnce({ files: ["a.ts"], truncated: false }).mockResolvedValueOnce(undefined);
    expect(cachedFileIndex("D:/a")).toBeUndefined();
    await loadFileIndex("D:/a");
    expect(cachedFileIndex("D:/a")?.files).toHaveLength(1);
    expect(await loadFileIndex("D:/a")).toBeUndefined();
    expect(cachedFileIndex("D:/a")?.files).toHaveLength(1);
    expect(cachedFileIndex("D:/b")).toBeUndefined();
  });

  it("最近文件按项目分开、去重、最新在前且有上限", () => {
    rememberFile("D:/a", "1.ts");
    rememberFile("D:/b", "other.ts");
    rememberFile("D:/a", "2.ts");
    rememberFile("D:/a", "1.ts");
    expect(recentFiles("D:/a")).toEqual(["1.ts", "2.ts"]);
    expect(recentFiles("D:/b")).toEqual(["other.ts"]);
    for (let index = 0; index < 40; index += 1) rememberFile("D:/a", `${index}.ts`);
    expect(recentFiles("D:/a")).toHaveLength(30);
    expect(recentFiles(null)).toEqual([]);
    localStorage.setItem("yachiyo-recent-files", "{坏数据");
    expect(recentFiles("D:/a")).toEqual([]);
  });
});
