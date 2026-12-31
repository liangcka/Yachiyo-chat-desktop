import { fireEvent, render, screen, waitFor } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { EditorView } from "./EditorView";
import type { EditorFileTab, EditorWorkspaceController } from "../../app/use-editor-workspace";

const codeEditor = vi.hoisted(() => ({
  addAction: vi.fn<(action: { run: (editor: unknown) => void }) => { dispose: () => void }>(() => ({ dispose: vi.fn() })),
  addCommand: vi.fn(),
  onDidLayoutChange: vi.fn(),
  onDidChangeCursorPosition: vi.fn(),
  setModel: vi.fn(),
  updateOptions: vi.fn(),
  saveViewState: vi.fn(),
  restoreViewState: vi.fn(),
  layout: vi.fn(),
  setSelection: vi.fn(),
  revealRangeInCenter: vi.fn(),
  focus: vi.fn(),
  dispose: vi.fn(),
}));

vi.mock("./monaco-loader", () => ({
  loadMonaco: vi.fn().mockResolvedValue({
    editor: {
      create: vi.fn().mockReturnValue(codeEditor),
      createModel: vi.fn().mockReturnValue({
        onDidChangeContent: vi.fn(),
        getValue: vi.fn().mockReturnValue(""),
        dispose: vi.fn(),
      }),
      setTheme: vi.fn(),
    },
    KeyMod: { CtrlCmd: 2048 },
    KeyCode: { KeyS: 49, KeyL: 42 },
  }),
  editorThemeFor: vi.fn().mockReturnValue("yachiyo-dark"),
}));

vi.mock("../../services/desktop-bridge", () => ({
  getDesktopWorkspaceRoot: vi.fn().mockResolvedValue("D:/test/my-workspace"),
  setDesktopWorkspaceRoot: vi.fn(async (path: string) => ({ ok: true, path: path.trim() || null })),
  listWorkspaceEntries: vi.fn().mockResolvedValue([
    { name: "index.ts", isDir: false },
    { name: "src", isDir: true },
  ]),
  pickDesktopFolder: vi.fn().mockResolvedValue("D:/test/another-project"),
}));

import { projectManager } from "../../services/project-manager";

describe("EditorView", () => {
  const createMockWorkspace = (override?: Partial<EditorWorkspaceController>): EditorWorkspaceController => ({
    tabs: [],
    activePath: null,
    activeTab: null,
    dirtyCount: 0,
    unsavedTabs: [],
    saving: false,
    reveal: null,
    openFile: vi.fn().mockResolvedValue(true),
    closeTab: vi.fn(),
    resetTabs: vi.fn(),
    setActive: vi.fn(),
    updateContent: vi.fn(),
    saveTab: vi.fn().mockResolvedValue(true),
    reloadTab: vi.fn().mockResolvedValue(undefined),
    isSaved: vi.fn().mockReturnValue(true),
    ...override,
  });

  const fileTab = (path: string): EditorFileTab => ({
    kind: "file",
    key: `D:/demo\u0000${path}`,
    workspace: "D:/demo",
    path,
    content: "",
    savedContent: "",
    bom: false,
    revision: 0,
    readOnly: false,
  });

  beforeEach(async () => {
    vi.clearAllMocks();
    localStorage.clear();
    await projectManager.switchProject(null);
  });

  it("未选择项目时展示左侧未选择项目与选择项目按钮，右侧显示打开工作区文件夹", async () => {
    const ws = createMockWorkspace();
    render(<EditorView workspace={ws} resolvedTheme="dark" />);

    expect(screen.getByLabelText("工作区文件浏览")).toBeInTheDocument();
    expect(screen.getByText("未选择项目")).toBeInTheDocument();
    expect(screen.getByRole("button", { name: /选择项目/ })).toBeInTheDocument();
    expect(screen.getByText("工作区代码编辑器")).toBeInTheDocument();
    expect(screen.getByText("打开工作区文件夹")).toBeInTheDocument();
  });

  it("已有文件树时，空状态文案只显示从左侧选择文件打开，不显示打开工作区文件夹按钮", async () => {
    const ws = createMockWorkspace();
    await projectManager.switchProject("D:/test/my-workspace");
    render(<EditorView workspace={ws} resolvedTheme="dark" />);

    expect(await screen.findByText("从左侧选择文件打开")).toBeInTheDocument();
    expect(screen.queryByText("打开工作区文件夹")).not.toBeInTheDocument();
  });

  it("支持折叠侧栏与通过展开按钮还原", () => {
    const ws = createMockWorkspace();
    render(<EditorView workspace={ws} resolvedTheme="dark" />);

    const collapseBtn = screen.getByTitle("折叠文件树侧栏");
    fireEvent.click(collapseBtn);

    expect(screen.queryByLabelText("工作区文件浏览")).not.toBeInTheDocument();

    const expandBtn = screen.getByTitle("展开工作区文件树");
    expect(expandBtn).toBeInTheDocument();

    fireEvent.click(expandBtn);
    expect(screen.getByLabelText("工作区文件浏览")).toBeInTheDocument();
  });

  it("当有打开的 tab 时展示对应 tab 标签并隐藏空状态提示", () => {
    const ws = createMockWorkspace({
      tabs: [
        {
          kind: "file",
          key: "D:/demo\u0000src/index.ts",
          workspace: "D:/demo",
          path: "src/index.ts",
          content: "console.log('hello');",
          savedContent: "console.log('hello');",
          bom: false,
          revision: 0,
          readOnly: false,
        },
      ],
      activePath: "src/index.ts",
    });

    render(<EditorView workspace={ws} resolvedTheme="dark" />);

    expect(screen.getByText("index.ts")).toBeInTheDocument();
    expect(screen.queryByText("工作区代码编辑器")).not.toBeInTheDocument();
  });

  it("编辑器显示出来后才跳到要求的位置，同一请求只处理一次", async () => {
    const tab = fileTab("src/a.ts");
    const ws = createMockWorkspace({ tabs: [tab], activeTab: tab, activePath: tab.path, reveal: { key: tab.key, location: { line: 12, column: 3 }, sequence: 1 } });
    const { rerender } = render(<EditorView workspace={ws} resolvedTheme="dark" hidden />);
    await waitFor(() => expect(codeEditor.setModel).toHaveBeenCalled());
    expect(codeEditor.setSelection).not.toHaveBeenCalled();

    rerender(<EditorView workspace={ws} resolvedTheme="dark" />);
    const range = { startLineNumber: 12, startColumn: 3, endLineNumber: 12, endColumn: 3 };
    expect(codeEditor.setSelection).toHaveBeenCalledWith(range);
    expect(codeEditor.revealRangeInCenter).toHaveBeenCalledWith(range);

    rerender(<EditorView workspace={{ ...ws, tabs: [tab] }} resolvedTheme="dark" />);
    expect(codeEditor.setSelection).toHaveBeenCalledTimes(1);
  });

  it("切换标签后恢复离开时的光标与滚动位置", async () => {
    const [first, second] = [fileTab("src/a.ts"), fileTab("src/b.ts")];
    const viewOf = (tab: EditorFileTab) => createMockWorkspace({ tabs: [first, second], activeTab: tab, activePath: tab.path });
    const { rerender } = render(<EditorView workspace={viewOf(first)} resolvedTheme="dark" />);
    await waitFor(() => expect(codeEditor.setModel).toHaveBeenCalled());

    codeEditor.saveViewState.mockReturnValueOnce({ id: "first" }).mockReturnValueOnce({ id: "second" });
    rerender(<EditorView workspace={viewOf(second)} resolvedTheme="dark" />);
    expect(codeEditor.restoreViewState).not.toHaveBeenCalled();
    rerender(<EditorView workspace={viewOf(first)} resolvedTheme="dark" />);
    expect(codeEditor.restoreViewState).toHaveBeenCalledWith({ id: "first" });
  });

  describe("关闭标签", () => {
    const dirty = { ...fileTab("src/a.ts"), content: "改过", savedContent: "原文" };
    const open = (tab: EditorFileTab, override?: Partial<EditorWorkspaceController>) => {
      const ws = createMockWorkspace({ tabs: [tab], activeTab: tab, activePath: tab.path, ...override });
      render(<EditorView workspace={ws} resolvedTheme="dark" />);
      return ws;
    };

    it("没有修改时直接关闭，中键与 Ctrl+W 也可以", () => {
      const ws = open(fileTab("src/a.ts"));
      fireEvent.click(screen.getByRole("button", { name: "关闭标签页" }));
      fireEvent(screen.getByRole("tab", { name: /a\.ts/u }), new MouseEvent("auxclick", { bubbles: true, button: 1 }));
      fireEvent.keyDown(window, { ctrlKey: true, key: "w" });
      expect(ws.closeTab).toHaveBeenCalledTimes(3);
      expect(screen.queryByRole("alertdialog")).not.toBeInTheDocument();
    });

    it("焦点在终端或弹窗里时 Ctrl+W 不关标签", () => {
      const ws = open(fileTab("src/a.ts"));
      render(<><div data-terminal=""><textarea aria-label="终端" /></div><div aria-modal="true"><input aria-label="弹窗" /></div></>);
      fireEvent.keyDown(screen.getByLabelText("终端"), { ctrlKey: true, key: "w" });
      fireEvent.keyDown(screen.getByLabelText("弹窗"), { ctrlKey: true, key: "w" });
      expect(ws.closeTab).not.toHaveBeenCalled();
    });

    it("有未保存的修改时先询问，取消后标签保留", () => {
      const ws = open(dirty);
      fireEvent.keyDown(window, { ctrlKey: true, key: "w" });
      expect(screen.getByRole("alertdialog", { name: "保存对 a.ts 的修改？" })).toBeInTheDocument();
      fireEvent.click(screen.getByRole("button", { name: "取消" }));
      expect(ws.closeTab).not.toHaveBeenCalled();
      fireEvent.click(screen.getByRole("button", { name: "关闭标签页" }));
      fireEvent.click(screen.getByRole("button", { name: "不保存" }));
      expect(ws.closeTab).toHaveBeenCalledExactlyOnceWith(dirty.key);
      expect(ws.saveTab).not.toHaveBeenCalled();
    });

    it("保存成功才关闭，保存失败时标签保留", async () => {
      const saveTab = vi.fn().mockResolvedValueOnce(false).mockResolvedValueOnce(true);
      const ws = open(dirty, { saveTab });
      fireEvent.click(screen.getByRole("button", { name: "关闭标签页" }));
      fireEvent.click(screen.getByRole("button", { name: "保存并关闭" }));
      await waitFor(() => expect(saveTab).toHaveBeenCalledTimes(1));
      expect(ws.closeTab).not.toHaveBeenCalled();
      fireEvent.click(screen.getByRole("button", { name: "关闭标签页" }));
      fireEvent.click(screen.getByRole("button", { name: "保存并关闭" }));
      await waitFor(() => expect(ws.closeTab).toHaveBeenCalledWith(dirty.key));
    });

    it("保存期间又继续输入时标签保留，同意关闭的只是确认时的内容", async () => {
      const saveTab = vi.fn().mockResolvedValue(true);
      const isSaved = vi.fn().mockReturnValue(false);
      const ws = open(dirty, { saveTab, isSaved });
      fireEvent.click(screen.getByRole("button", { name: "关闭标签页" }));
      fireEvent.click(screen.getByRole("button", { name: "保存并关闭" }));
      await waitFor(() => expect(isSaved).toHaveBeenCalledWith(dirty.key, dirty.content));
      expect(ws.closeTab).not.toHaveBeenCalled();
    });
  });

  it("保存失败时说明原因，可以重试", () => {
    const tab = { ...fileTab("src/a.ts"), content: "改过", saveError: "拒绝访问。" };
    const ws = createMockWorkspace({ tabs: [tab], activeTab: tab, activePath: tab.path });
    render(<EditorView workspace={ws} resolvedTheme="dark" />);
    expect(screen.getByRole("alert")).toHaveTextContent("没有保存成功，修改仍保留在这个标签里。拒绝访问。");
    fireEvent.click(screen.getByRole("button", { name: "重试" }));
    expect(ws.saveTab).toHaveBeenCalledWith(tab.key);
  });

  it("把选中的行引用到对话：已保存时给出行号，未保存时带上文字", async () => {
    const tab = { ...fileTab("src/a.ts"), content: "一", savedContent: "一" };
    const onReference = vi.fn();
    const view = (current: EditorFileTab) => (
      <EditorView workspace={createMockWorkspace({ tabs: [current], activeTab: current, activePath: current.path })} resolvedTheme="dark" onReference={onReference} />
    );
    const { rerender } = render(view(tab));
    await waitFor(() => expect(codeEditor.addAction).toHaveBeenCalled());
    const run = codeEditor.addAction.mock.calls[0]![0].run;
    const selected = (startLineNumber: number, endLineNumber: number, endColumn: number) => ({
      getSelection: () => ({ startLineNumber, endLineNumber, startColumn: 1, endColumn, isEmpty: () => startLineNumber === endLineNumber && endColumn === 1 }),
      getModel: () => ({ getValueInRange: () => "const a = 1;" }),
    });
    run(selected(3, 6, 1));
    expect(onReference).toHaveBeenLastCalledWith("@src/a.ts:3-5 ");
    run(selected(4, 4, 1));
    expect(onReference).toHaveBeenLastCalledWith("@src/a.ts ");
    rerender(view({ ...tab, content: "改过" }));
    run(selected(3, 3, 9));
    expect(onReference).toHaveBeenLastCalledWith("src/a.ts 第 3 行（未保存）\n```typescript\nconst a = 1;\n```\n");
  });
});
