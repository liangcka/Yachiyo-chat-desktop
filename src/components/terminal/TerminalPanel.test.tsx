import { createRef } from "react";
import { act, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { terminalClient as client } from "../../services/terminal-client";
import { subscribeWorkspaceFilesChanged, type WorkspaceFilesChanged } from "../../services/workspace-events";
import TerminalPanel, { type TerminalPanelHandle } from "./TerminalPanel";

const info = { id: 1, name: "cmd", shell: "cmd", workspace: "D:/web" };
const pty = vi.hoisted((): {
  selection: string;
  input: (data: string) => void;
  inputs: Array<(data: string) => void>;
  title: (name: string) => void;
  receive: (data: Uint8Array | number, done: () => void, replay?: boolean) => void;
  parsed: () => void;
} => ({
  selection: "",
  input: () => {},
  inputs: [],
  title: () => {},
  receive: () => {},
  parsed: () => {},
}));

vi.mock("../../services/terminal-client", () => ({
  terminalClient: {
    shells: vi.fn(async () => [{ id: "cmd", name: "cmd" }]),
    list: vi.fn(async () => []),
    open: vi.fn(async () => info),
    close: vi.fn(async () => {}),
    attach: vi.fn((_id, receive) => { pty.receive = receive; return () => {}; }),
    resize: vi.fn(async () => {}),
    write: vi.fn(async () => {}),
  },
}));

vi.mock("@xterm/xterm", () => ({
  Terminal: class {
    unicode = {};
    options = {};
    buffer = { active: { length: 1, getLine: () => ({ translateToString: () => "最后一行" }) } };
    loadAddon() {}
    open() {}
    dispose() {}
    focus() {}
    attachCustomKeyEventHandler() {}
    onResize() {}
    onData(fn: typeof pty.input) { pty.input = fn; pty.inputs.push(fn); }
    onTitleChange(fn: typeof pty.title) { pty.title = fn; }
    write(bytes: Uint8Array, done: () => void) {
      if (bytes[0] === 27) pty.input("\x1b[1;1R");
      pty.parsed = done;
    }
    getSelection() { return pty.selection; }
  },
}));
vi.mock("@xterm/addon-fit", () => ({ FitAddon: class { fit() {} } }));
vi.mock("@xterm/addon-web-links", () => ({ WebLinksAddon: class {} }));
vi.mock("@xterm/addon-unicode11", () => ({ Unicode11Addon: class {} }));

const props = {
  open: true, focusRequest: 1, workspace: "D:/web", theme: "dark" as const, ja: false,
  onHide: vi.fn(), onEmpty: vi.fn(), onReference: vi.fn(),
};
afterEach(() => { vi.unstubAllGlobals(); });
beforeEach(() => {
  vi.stubGlobal("ResizeObserver", class { observe() {} disconnect() {} });
  vi.clearAllMocks();
  pty.selection = "";
  pty.inputs = [];
});

it("首次打开创建会话，解析后确认，折叠和切项目不重建，引用选区优先", async () => {
  const { rerender } = render(<TerminalPanel {...props} />);
  await screen.findByText("cmd", { selector: "button" });
  await waitFor(() => expect(client.attach).toHaveBeenCalled());
  const ack = vi.fn();
  act(() => pty.receive(new Uint8Array([228]), ack));
  expect(ack).not.toHaveBeenCalled();
  pty.parsed();
  expect(ack).toHaveBeenCalledOnce();
  rerender(<TerminalPanel {...props} open={false} />);
  rerender(<TerminalPanel {...props} workspace="D:/other" />);
  expect(client.open).toHaveBeenCalledOnce();
  expect(screen.getByText(/web/)).toBeInTheDocument();
  act(() => pty.title("C:\\Windows\\System32\\cmd.exe - npm test"));
  expect(await screen.findByText(/npm test/)).not.toHaveTextContent("System32");
  const quote = screen.getByRole("button", { name: "引用到对话" });
  fireEvent.click(quote);
  expect(props.onReference).toHaveBeenCalledWith(expect.stringContaining("最后一行"));
  pty.selection = "选中的报错";
  fireEvent.click(quote);
  expect(props.onReference).toHaveBeenLastCalledWith(expect.stringContaining("选中的报错"));
  expect(props.onReference).toHaveBeenLastCalledWith(expect.stringContaining("npm test"));
});

it("离开终端时通知其他视图重新读取，在面板内部移动焦点不通知", async () => {
  vi.mocked(client.list).mockResolvedValueOnce([info]);
  const events: WorkspaceFilesChanged[] = [];
  const unsubscribe = subscribeWorkspaceFilesChanged((event) => events.push(event));
  render(<><TerminalPanel {...props} workspace="D:/other" /><button type="button">别处</button></>);
  await waitFor(() => expect(client.attach).toHaveBeenCalled());
  const quote = screen.getByRole("button", { name: "引用到对话" });
  act(() => quote.focus());
  act(() => screen.getByRole("button", { name: "新建终端" }).focus());
  expect(events).toEqual([]);
  act(() => screen.getByRole("button", { name: "别处" }).focus());
  // 以终端自己的项目为准，与界面当前项目无关
  expect(events).toEqual([{ workspace: "D:/web" }]);
  unsubscribe();
});

it("外部可以要求新建终端，在当前项目中打开", async () => {
  vi.mocked(client.list).mockResolvedValueOnce([info]);
  const handle = createRef<TerminalPanelHandle>();
  render(<TerminalPanel {...props} ref={handle} workspace="D:/other" />);
  await waitFor(() => expect(client.attach).toHaveBeenCalled());
  await act(async () => handle.current?.create());
  expect(client.open).toHaveBeenCalledExactlyOnceWith("D:/other", undefined);
});

it("刷新接回退出会话，回车沿用原项目和 Shell", async () => {
  vi.mocked(client.list).mockResolvedValueOnce([info]);
  vi.mocked(client.open).mockResolvedValueOnce({ ...info, id: 2 });
  render(<TerminalPanel {...props} workspace={null} />);
  await waitFor(() => expect(client.attach).toHaveBeenCalled());
  expect(client.open).not.toHaveBeenCalled();
  act(() => pty.receive(37, () => {}));
  expect(screen.getByText(/37/)).toBeVisible();
  act(() => pty.input("\r"));
  await waitFor(() => expect(client.open).toHaveBeenCalledWith(info.workspace, info.shell));
});

it("重启后的标签留在原位，并保留自定义名称", async () => {
  vi.mocked(client.list).mockResolvedValueOnce([info, { ...info, id: 5, name: "pwsh" }]);
  vi.mocked(client.open).mockResolvedValueOnce({ ...info, id: 9 });
  render(<TerminalPanel {...props} />);
  await waitFor(() => expect(client.attach).toHaveBeenCalledTimes(2));
  fireEvent.doubleClick(screen.getByText("cmd", { selector: "button" }));
  const input = screen.getByRole("textbox", { name: "重命名终端" });
  fireEvent.change(input, { target: { value: "开发服务" } });
  fireEvent.blur(input);
  const first = vi.mocked(client.attach).mock.calls.find(([id]) => id === info.id)![1];
  act(() => first(1, () => {}));
  act(() => pty.inputs[0]("\r"));
  await waitFor(() => expect(client.open).toHaveBeenCalledOnce());
  await waitFor(() => expect(screen.queryByRole("status")).toBeNull());
  const names = screen.getAllByRole("button", { pressed: true }).concat(screen.getAllByRole("button", { pressed: false }));
  expect(names.map((node) => node.textContent)).toEqual(["开发服务", "pwsh"]);
  expect(client.close).toHaveBeenCalledWith(info.id);
});

it("打开失败显示原因，可重试", async () => {
  vi.mocked(client.open).mockRejectedValueOnce("无法托管终端进程树");
  render(<TerminalPanel {...props} />);
  expect(await screen.findByRole("alert")).toHaveTextContent("无法托管终端进程树");
  fireEvent.click(screen.getByRole("button", { name: "新建终端" }));
  await waitFor(() => expect(client.attach).toHaveBeenCalled());
});

it("回放已确认的查询不向 shell 重发光标应答，新输出仍正常应答", async () => {
  render(<TerminalPanel {...props} />);
  await waitFor(() => expect(client.attach).toHaveBeenCalled());
  const query = new Uint8Array([27, 91, 54, 110]);
  act(() => pty.receive(query, vi.fn(), true));
  pty.parsed();
  await act(async () => {});
  expect(client.write).not.toHaveBeenCalled();
  act(() => pty.receive(query, vi.fn()));
  await waitFor(() => expect(client.write).toHaveBeenCalledWith(info.id, "\x1b[1;1R"));
});
