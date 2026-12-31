import { act, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { rememberFile } from "../../features/palette/file-index";
import { listWorkspaceFiles, searchWorkspaceContent, type ContentFile, type ContentSummary } from "../../services/desktop-bridge";
import { CommandPalette, type CommandPaletteProps } from "./CommandPalette";

const platform = vi.hoisted(() => ({ desktop: false }));
vi.mock("../../services/app-platform", () => ({ isDesktopApp: () => platform.desktop }));
vi.mock("../../services/desktop-bridge", () => ({ listWorkspaceFiles: vi.fn(), searchWorkspaceContent: vi.fn() }));

it("搜索并通过键盘执行命令，Escape 关闭", () => {
  const run = vi.fn(); const close = vi.fn();
  render(<CommandPalette onClose={close} commands={[{ id: "settings", label: "联网搜索", group: "设置", run }, { id: "chat", label: "项目讨论", group: "对话", run: vi.fn() }]} />);
  const input = screen.getByRole("combobox");
  expect(input).toHaveFocus();
  fireEvent.change(input, { target: { value: "联网" } });
  expect(screen.getAllByRole("option")).toHaveLength(1);
  fireEvent.keyDown(input, { key: "Enter" });
  expect(run).toHaveBeenCalledOnce(); expect(close).toHaveBeenCalledOnce();
  fireEvent.keyDown(input, { key: "Escape" }); expect(close).toHaveBeenCalledTimes(2);
});

describe("桌面版命令面板", () => {
  // 文件清单按项目缓存在模块里，每个用例用不同的项目避免互相影响
  let project = 0;
  let workspace = "";
  const input = () => screen.getByRole("combobox");
  const type = (value: string) => fireEvent.change(input(), { target: { value } });
  const options = () => screen.queryAllByRole("option").map((option) => option.textContent);
  const open = (props: Partial<CommandPaletteProps> = {}) => {
    const spies = { onClose: vi.fn(), onOpenFile: vi.fn(), onPickProject: vi.fn() };
    render(<CommandPalette commands={[]} workspace={workspace} {...spies} {...props} />);
    return spies;
  };

  beforeEach(() => {
    platform.desktop = true;
    localStorage.clear();
    workspace = `D:/demo-${(project += 1)}`;
    vi.mocked(listWorkspaceFiles).mockReset().mockResolvedValue({ files: ["README.md", "src/app.ts", "src/moon.ts"], truncated: false });
    vi.mocked(searchWorkspaceContent).mockReset().mockResolvedValue({ matches: 0, files: 0, limited: false });
  });

  it("先列最近打开的文件，当前文件排在最近记录的末尾", async () => {
    rememberFile(workspace, "src/app.ts");
    rememberFile(workspace, "src/moon.ts");
    const { onOpenFile, onClose } = open({ currentFile: { path: "src/moon.ts", lines: 10 } });
    await waitFor(() => expect(options()).toEqual(["app.tssrc", "moon.tssrc", "README.md"]));
    fireEvent.keyDown(input(), { key: "Enter" });
    expect(onClose).toHaveBeenCalledOnce();
    expect(onOpenFile).toHaveBeenCalledWith("src/app.ts", undefined);
  });

  it("文件名后可以带行号；输入法选词时的回车不触发打开", async () => {
    const { onOpenFile } = open();
    await waitFor(() => expect(options()).toHaveLength(3));
    type("moon:12:3");
    expect(options()).toEqual(["moon.tssrc"]);
    fireEvent.keyDown(input(), { key: "Enter", isComposing: true });
    expect(onOpenFile).not.toHaveBeenCalled();
    fireEvent.keyDown(input(), { key: "Enter" });
    expect(onOpenFile).toHaveBeenCalledWith("src/moon.ts", { line: 12, column: 3 });
  });

  it("方向键循环移动，点击列表项直接打开", async () => {
    const { onOpenFile } = open();
    await waitFor(() => expect(options()).toHaveLength(3));
    const selected = () => screen.getAllByRole("option").findIndex((option) => option.getAttribute("aria-selected") === "true");
    fireEvent.keyDown(input(), { key: "ArrowUp" });
    expect(selected()).toBe(2);
    expect(input()).toHaveAttribute("aria-activedescendant", screen.getAllByRole("option")[2].id);
    fireEvent.keyDown(input(), { key: "ArrowDown" });
    expect(selected()).toBe(0);
    fireEvent.click(screen.getByText("moon.ts"));
    expect(onOpenFile).toHaveBeenCalledWith("src/moon.ts", undefined);
  });

  it("开头的符号切换模式，底部按钮保留已输入的内容；不可用的命令不执行", () => {
    const stop = vi.fn();
    const { onClose } = open({ initialQuery: ">", commands: [{ id: "stop", label: "停止当前任务", group: "命令", unavailable: "没有正在运行的任务", run: stop }] });
    expect(input()).toHaveAccessibleName("搜索命令、对话、模型或设置");
    expect(screen.getByRole("option")).toHaveAttribute("aria-disabled", "true");
    expect(screen.getByRole("option")).toHaveTextContent("没有正在运行的任务");
    fireEvent.keyDown(input(), { key: "Enter" });
    expect(stop).not.toHaveBeenCalled();
    expect(onClose).not.toHaveBeenCalled();
    type(">停止");
    fireEvent.click(screen.getByRole("button", { name: "文件" }));
    expect(input()).toHaveValue("停止");
    expect(input()).toHaveFocus();
  });

  it("跳到行：超出范围时落在最后一行，没有打开文件时说明原因", () => {
    const { onOpenFile } = open({ initialQuery: ":", currentFile: { path: "src/app.ts", lines: 40 } });
    expect(screen.getByText("输入行号（1 到 40）")).toBeInTheDocument();
    type("：99");
    fireEvent.keyDown(input(), { key: "Enter" });
    expect(onOpenFile).toHaveBeenCalledWith("src/app.ts", { line: 40 });
  });

  it("没有项目时提供打开项目的入口", () => {
    const { onPickProject } = open({ workspace: null });
    fireEvent.click(screen.getByRole("button", { name: "打开项目" }));
    expect(onPickProject).toHaveBeenCalledOnce();
    expect(listWorkspaceFiles).not.toHaveBeenCalled();
  });

  it("清单读不到时说明原因，不会一直显示读取中", async () => {
    vi.mocked(listWorkspaceFiles).mockResolvedValue(undefined);
    open({ initialQuery: "moon" });
    expect(screen.getByText("正在读取文件清单…")).toBeInTheDocument();
    expect(await screen.findByText("读取文件清单失败")).toBeInTheDocument();
  });

  it("Tab 只在面板内循环，关闭后焦点回到原处", () => {
    const { unmount } = render(<button type="button">外面</button>);
    screen.getByRole("button", { name: "外面" }).focus();
    const palette = render(<CommandPalette commands={[]} workspace={workspace} onClose={vi.fn()} />);
    fireEvent.keyDown(input(), { key: "Tab", shiftKey: true });
    expect(screen.getByRole("button", { name: "行" })).toHaveFocus();
    fireEvent.keyDown(screen.getByRole("button", { name: "行" }), { key: "Tab" });
    expect(input()).toHaveFocus();
    palette.unmount();
    expect(screen.getByRole("button", { name: "外面" })).toHaveFocus();
    unmount();
  });

  describe("搜索内容", () => {
    const file = (path: string, line: number): ContentFile => ({ path, matches: [{ line, column: 7, endColumn: 11, text: "const moon = 1;", start: 6, end: 10 }] });
    /** 每次搜索的回调与结束时机都由用例控制 */
    const control = () => {
      const searches: { text: string; emit: (files: ContentFile[]) => void; finish: (outcome: ContentSummary | { error: string }) => void }[] = [];
      vi.mocked(searchWorkspaceContent).mockImplementation((_workspace, query, onFiles) => new Promise((resolve) => {
        searches.push({ text: query.text, emit: onFiles, finish: resolve });
      }));
      return searches;
    };

    it("结果分批到达即显示，结束后给出数量；打开时选中命中的文字", async () => {
      const searches = control();
      const { onOpenFile } = open({ initialQuery: "%moon" });
      expect(input()).toHaveValue("%moon");
      await waitFor(() => expect(searches).toHaveLength(1));
      act(() => searches[0].emit([file("src/a.ts", 3)]));
      expect(options()).toEqual(["3const moon = 1;"]);
      expect(within(screen.getByRole("option")).getByText("moon").tagName).toBe("MARK");
      act(() => searches[0].emit([file("src/b.ts", 9)]));
      await act(async () => searches[0].finish({ matches: 2, files: 2, limited: false }));
      expect(screen.getByRole("status")).toHaveTextContent("2 个文件，2 处");
      fireEvent.keyDown(input(), { key: "ArrowDown" });
      fireEvent.keyDown(input(), { key: "Enter" });
      expect(onOpenFile).toHaveBeenCalledWith("src/b.ts", { line: 9, column: 7, endLine: 9, endColumn: 11 });
    });

    it("结束的消息先到时，之后到达的结果仍会显示", async () => {
      const searches = control();
      open({ initialQuery: "%moon" });
      await waitFor(() => expect(searches).toHaveLength(1));
      await act(async () => searches[0].finish({ matches: 1, files: 1, limited: false }));
      act(() => searches[0].emit([file("src/late.ts", 1)]));
      expect(screen.getByText("late.ts")).toBeInTheDocument();
    });

    it("改了搜索词后旧结果先保留并变淡，旧搜索的消息不再混入", async () => {
      const searches = control();
      open({ initialQuery: "%moon" });
      await waitFor(() => expect(searches).toHaveLength(1));
      act(() => searches[0].emit([file("src/old.ts", 1)]));
      type("%star");
      expect(screen.getByRole("listbox")).toHaveAttribute("aria-busy", "true");
      expect(screen.getByText("old.ts")).toBeInTheDocument();
      await waitFor(() => expect(searches.map((search) => search.text)).toEqual(["moon", "", "star"]));
      act(() => searches[0].emit([file("src/stale.ts", 1)]));
      expect(screen.queryByText("stale.ts")).not.toBeInTheDocument();
      act(() => searches[2].emit([file("src/new.ts", 1)]));
      expect(screen.getByText("new.ts")).toBeInTheDocument();
      expect(screen.queryByText("old.ts")).not.toBeInTheDocument();
    });

    it("清空后重新搜索同一个词，结果不会重复", async () => {
      const searches = control();
      open({ initialQuery: "%moon" });
      await waitFor(() => expect(searches).toHaveLength(1));
      act(() => searches[0].emit([file("src/a.ts", 3)]));
      await act(async () => searches[0].finish({ matches: 1, files: 1, limited: false }));
      type("%");
      type("%moon");
      await waitFor(() => expect(searches).toHaveLength(2));
      act(() => searches[1].emit([file("src/a.ts", 3)]));
      act(() => searches[1].emit([file("src/b.ts", 5)]));
      expect(options()).toEqual(["3const moon = 1;", "5const moon = 1;"]);
    });

    it("可以用按钮或快捷键切换匹配方式，并在下次打开时沿用", async () => {
      open({ initialQuery: "%moon" });
      await waitFor(() => expect(searchWorkspaceContent).toHaveBeenCalledOnce());
      fireEvent.keyDown(input(), { key: "r", code: "KeyR", altKey: true });
      await waitFor(() => expect(searchWorkspaceContent).toHaveBeenLastCalledWith(workspace, { text: "moon", caseSensitive: false, wholeWord: false, regex: true }, expect.any(Function)));
      fireEvent.click(screen.getByRole("button", { name: "区分大小写 (Alt+C)" }));
      await waitFor(() => expect(searchWorkspaceContent).toHaveBeenLastCalledWith(workspace, { text: "moon", caseSensitive: true, wholeWord: false, regex: true }, expect.any(Function)));
      expect(JSON.parse(localStorage.getItem("yachiyo-content-search-options") ?? "")).toEqual({ caseSensitive: true, wholeWord: false, regex: true });
    });

    it("正则写错时只给出原因", async () => {
      const searches = control();
      open({ initialQuery: "%(" });
      await waitFor(() => expect(searches).toHaveLength(1));
      await act(async () => searches[0].finish({ error: "正则表达式无效：regex parse error:\n    (\n    ^\nerror: unclosed group" }));
      expect(screen.getByText("正则表达式有误：unclosed group")).toBeInTheDocument();
    });

    it("关闭时中止还在进行的搜索，再次打开时带入上次的搜索词", async () => {
      const searches = control();
      const first = render(<CommandPalette commands={[]} workspace={workspace} initialQuery="%moon phase" onClose={vi.fn()} />);
      await waitFor(() => expect(searches).toHaveLength(1));
      first.unmount();
      expect(searches.map((search) => search.text)).toEqual(["moon phase", ""]);
      open({ initialQuery: "%" });
      expect(input()).toHaveValue("%moon phase");
      expect((input() as HTMLInputElement).selectionStart).toBe(1);
    });
  });
});
