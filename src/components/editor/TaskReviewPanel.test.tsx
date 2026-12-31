import { act, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { TaskReviewPanel } from "./TaskReviewPanel";
import {
  keepRunChange,
  listRunChanges,
  readRunChange,
  restoreRunChange,
  revertRunChange,
  revertRunChanges,
  type RunChangeContent,
  type RunFileChange,
} from "../../services/desktop-bridge";
import { emitWorkspaceFilesChanged, subscribeWorkspaceFilesChanged, type WorkspaceFilesChanged } from "../../services/workspace-events";

vi.mock("../../services/desktop-bridge", () => ({
  listRunChanges: vi.fn(),
  readRunChange: vi.fn(),
  revertRunChange: vi.fn(),
  revertRunChanges: vi.fn(),
  keepRunChange: vi.fn(),
  restoreRunChange: vi.fn(),
}));

const baseline = `${Array.from({ length: 30 }, (_, index) => `line ${index + 1}`).join("\n")}\n`;
const current = baseline.replace("line 2\n", "line 2 Agent 一\n").replace("line 28\n", "line 28 Agent 二\n");

function change(extra: Partial<RunFileChange> = {}): RunFileChange {
  return {
    path: "src/app.ts",
    kind: "modified",
    state: "agent",
    source: "file_tool",
    calls: ["call-1"],
    baseline: { present: true, digest: "d-base" },
    agent: { present: true, digest: "d-current" },
    current: { present: true, digest: "d-current" },
    ...extra,
  };
}

function content(entry: RunFileChange, before = baseline, after = current): RunChangeContent {
  return {
    change: entry,
    baseline: { present: entry.baseline.present, content: before, digest: "d-base", lossless: true, bom: false },
    current: { present: entry.current.present, content: after, digest: "d-current", lossless: true, bom: false },
  };
}

/** 着色后一行代码会拆成多个片段，按整行文字查找 */
const line = (text: string) => (_: string, node: Element | null) => node?.tagName === "CODE" && node.textContent === text;
/** 增删行数由两个颜色不同的片段组成 */
const counts = (text: string) => (_: string, node: Element | null) => node?.className === "line-counts" && node.textContent === text;

/** 按钮在文件内容读完之前就显示但不可用，避免接受还没看到的内容 */
async function ready(name: string | RegExp): Promise<HTMLElement> {
  const button = await screen.findByRole("button", { name });
  await waitFor(() => {
    expect(button).toBeEnabled();
    expect(button).not.toHaveAttribute("aria-disabled", "true");
  });
  return button;
}

describe("本次任务改动审阅", () => {
  beforeEach(() => {
    vi.mocked(listRunChanges).mockReset();
    vi.mocked(readRunChange).mockReset();
    vi.mocked(revertRunChange).mockReset();
    vi.mocked(revertRunChanges).mockReset();
    vi.mocked(keepRunChange).mockReset();
    vi.mocked(restoreRunChange).mockReset();
  });

  it("只撤销所选块：提交按块合并后的内容并核对当前版本，未选块保持现状", async () => {
    const entry = change();
    vi.mocked(listRunChanges).mockResolvedValue([entry]);
    vi.mocked(readRunChange).mockResolvedValue(content(entry));
    vi.mocked(revertRunChange).mockResolvedValue({ ok: true, change: { ...entry, state: "reviewed" } });
    const events: WorkspaceFilesChanged[] = [];
    const unsubscribe = subscribeWorkspaceFilesChanged((event) => events.push(event));

    render(<TaskReviewPanel workspace="D:/alpha" runId="run-1" />);
    const picks = await screen.findAllByRole("checkbox", { name: "撤销此块" });
    expect(picks).toHaveLength(2);
    expect(screen.getByRole("button", { name: /撤销所选块/ })).toBeDisabled();
    fireEvent.click(picks[0]!);
    fireEvent.click(screen.getByRole("button", { name: /撤销所选块/ }));

    await waitFor(() => expect(revertRunChange).toHaveBeenCalledOnce());
    expect(revertRunChange).toHaveBeenCalledWith("D:/alpha", "run-1", "src/app.ts", "d-current", baseline.replace("line 28\n", "line 28 Agent 二\n"));
    expect(await screen.findByText("已撤销所选改动，其余改动保持不变。")).toBeInTheDocument();
    expect(events).toContainEqual({ workspace: "D:/alpha", paths: ["src/app.ts"] });
    unsubscribe();
  });

  it("任务进行中陆续出现新文件；别的文件变化时保留勾选，正在看的文件变化后勾选作废", async () => {
    vi.mocked(listRunChanges).mockResolvedValue([]);
    render(<TaskReviewPanel workspace="D:/alpha" runId="run-1" running />);
    expect(await screen.findByText("还没有改动文件")).toBeInTheDocument();

    const entry = change();
    vi.mocked(listRunChanges).mockResolvedValue([entry]);
    vi.mocked(readRunChange).mockResolvedValue(content(entry));
    act(() => emitWorkspaceFilesChanged({ workspace: "D:/alpha", paths: ["src/app.ts"] }));
    fireEvent.click((await screen.findAllByRole("checkbox", { name: "撤销此块" }))[1]!);

    vi.mocked(listRunChanges).mockResolvedValue([entry, change({ path: "src/other.ts" })]);
    act(() => emitWorkspaceFilesChanged({ workspace: "D:/alpha", paths: ["src/other.ts"] }));
    await screen.findByRole("button", { name: /src\/other\.ts/ });
    expect(screen.getAllByRole("checkbox", { name: "撤销此块" })[1]).toBeChecked();

    const next = content(entry, baseline, current.replace("line 15\n", "line 15 Agent 三\n"));
    vi.mocked(readRunChange).mockResolvedValue({ ...next, current: { ...next.current, digest: "d-next" } });
    act(() => emitWorkspaceFilesChanged({ workspace: "D:/alpha", paths: ["src/app.ts"] }));
    await waitFor(() => expect(screen.getAllByRole("checkbox", { name: "撤销此块" })).toHaveLength(3));
    for (const box of screen.getAllByRole("checkbox", { name: "撤销此块" })) expect(box).not.toBeChecked();
  });

  it("转去提交时只带上这次任务还保留着的文件", async () => {
    vi.mocked(listRunChanges).mockResolvedValue([change(), change({ path: "a.ts", state: "reviewed" }), change({ path: "b.ts", state: "reverted" })]);
    vi.mocked(readRunChange).mockResolvedValue(content(change()));
    const onCommit = vi.fn();
    const view = render(<TaskReviewPanel workspace="D:/alpha" runId="run-1" onCommit={onCommit} />);
    fireEvent.click(await screen.findByRole("button", { name: "去提交" }));
    expect(onCommit).toHaveBeenCalledExactlyOnceWith(["src/app.ts", "a.ts"]);
    // 任务属于其他项目时没有这个入口
    view.rerender(<TaskReviewPanel workspace="D:/alpha" runId="run-1" />);
    expect(screen.queryByRole("button", { name: "去提交" })).toBeNull();
  });

  it("磁盘版本已变化时不覆盖，显示原因并重新读取", async () => {
    const entry = change();
    vi.mocked(listRunChanges).mockResolvedValue([entry]);
    vi.mocked(readRunChange).mockResolvedValue(content(entry));
    vi.mocked(revertRunChange).mockResolvedValue({ ok: false, conflict: true, error: "文件 'src/app.ts' 已在别处被修改" });

    render(<TaskReviewPanel workspace="D:/alpha" runId="run-1" />);
    fireEvent.click(await ready(/撤销整个文件/));

    expect(await screen.findByRole("alert")).toHaveTextContent("未覆盖：文件 'src/app.ts' 已在别处被修改");
    expect(revertRunChange).toHaveBeenCalledWith("D:/alpha", "run-1", "src/app.ts", "d-current");
    await waitFor(() => expect(listRunChanges).toHaveBeenCalledTimes(2));
  });

  it("冲突文件不提供撤销与保留，只说明原因", async () => {
    const entry = change({ state: "conflict" });
    vi.mocked(listRunChanges).mockResolvedValue([entry]);
    vi.mocked(readRunChange).mockResolvedValue(content(entry));

    render(<TaskReviewPanel workspace="D:/alpha" runId="run-1" />);
    expect(await screen.findByRole("alert")).toHaveTextContent("不能直接撤销");
    expect(screen.queryByRole("button", { name: /撤销/ })).toBeNull();
    expect(screen.queryByRole("button", { name: /保留/ })).toBeNull();
    expect(screen.queryByRole("checkbox")).toBeNull();
  });

  it("新文件撤销即删除；保留只记录审阅结果，不写文件内容", async () => {
    const added = change({ path: "src/new.ts", kind: "added", baseline: { present: false } });
    const modified = change();
    vi.mocked(listRunChanges).mockResolvedValue([added, modified]);
    vi.mocked(readRunChange).mockImplementation(async (_workspace, _run, path) => (path === "src/new.ts" ? content(added, "", "export {};\n") : content(modified)));
    vi.mocked(revertRunChange).mockResolvedValue({ ok: true, change: { ...added, state: "reverted" } });
    vi.mocked(keepRunChange).mockResolvedValue({ ok: true, change: { ...modified, state: "reviewed" } });

    render(<TaskReviewPanel workspace="D:/alpha" runId="run-1" />);
    fireEvent.click(await ready(/撤销（删除新文件）/));
    await waitFor(() => expect(revertRunChange).toHaveBeenCalledWith("D:/alpha", "run-1", "src/new.ts", "d-current"));

    fireEvent.click(screen.getByRole("button", { name: /src\/app\.ts/ }));
    fireEvent.click(await ready(/保留/));
    await waitFor(() => expect(keepRunChange).toHaveBeenCalledWith("D:/alpha", "run-1", "src/app.ts", "d-current"));
  });

  it("已撤销的文件可以恢复 Agent 版本，核对的是界面上看到的版本", async () => {
    const entry = change({ state: "reverted", current: { present: true, digest: "d-base" } });
    vi.mocked(listRunChanges).mockResolvedValue([entry]);
    vi.mocked(readRunChange).mockResolvedValue(content(entry, baseline, baseline));
    vi.mocked(restoreRunChange).mockResolvedValue({ ok: true, change: { ...entry, state: "agent" } });

    render(<TaskReviewPanel workspace="D:/alpha" runId="run-1" />);
    fireEvent.click(await screen.findByRole("button", { name: /恢复 Agent 版本/ }));
    await waitFor(() => expect(restoreRunChange).toHaveBeenCalledWith("D:/alpha", "run-1", "src/app.ts", "d-base"));
  });

  it("撤销后又在别处改过的文件，从提示里恢复 Agent 版本时不会覆盖新的修改", async () => {
    const entry = change();
    const reverted = change({ state: "reverted", current: { present: true, digest: "d-base" } });
    vi.mocked(listRunChanges).mockResolvedValue([entry]);
    vi.mocked(readRunChange).mockResolvedValue(content(entry));
    vi.mocked(revertRunChange).mockResolvedValue({ ok: true, change: reverted });
    vi.mocked(restoreRunChange).mockResolvedValue({ ok: false, conflict: true, error: "文件 'src/app.ts' 已在别处被修改" });
    render(<TaskReviewPanel workspace="D:/alpha" runId="run-1" />);
    fireEvent.click(await ready(/撤销整个文件/));
    await screen.findByText("已撤销该文件的本次改动。");

    // 用户在编辑器里接着改了这个文件
    const edited = change({ state: "conflict", current: { present: true, digest: "d-edited" } });
    vi.mocked(listRunChanges).mockResolvedValue([edited]);
    vi.mocked(readRunChange).mockResolvedValue({ ...content(edited), current: { ...content(edited).current, digest: "d-edited" } });
    act(() => emitWorkspaceFilesChanged({ workspace: "D:/alpha", paths: ["src/app.ts"] }));
    await screen.findByText(/在本次任务写入之后又被修改/);

    fireEvent.click(screen.getByRole("button", { name: /恢复 Agent 版本/ }));
    await waitFor(() => expect(restoreRunChange).toHaveBeenCalledExactlyOnceWith("D:/alpha", "run-1", "src/app.ts", "d-base"));
    expect(await screen.findByText(/未覆盖：文件 'src\/app\.ts' 已在别处被修改/)).toBeInTheDocument();
  });

  it("撤销全部待处理只提交待处理文件及其版本，已处理与冲突的文件不在其中", async () => {
    const pendingA = change({ path: "a.ts", current: { present: true, digest: "d-a" } });
    const pendingB = change({ path: "b.ts", kind: "added", baseline: { present: false }, current: { present: true, digest: "d-b" } });
    const kept = change({ path: "c.ts", state: "reviewed" });
    const conflict = change({ path: "d.ts", state: "conflict" });
    vi.mocked(listRunChanges).mockResolvedValue([pendingA, pendingB, kept, conflict]);
    vi.mocked(readRunChange).mockResolvedValue(content(pendingA));
    vi.mocked(revertRunChanges).mockResolvedValue({ ok: false, conflict: true, error: "文件 'a.ts' 已在别处被修改，请刷新后再处理。没有撤销任何文件。" });

    render(<TaskReviewPanel workspace="D:/alpha" runId="run-1" />);
    fireEvent.click(await screen.findByRole("button", { name: /撤销全部待处理（2）/ }));
    await waitFor(() => expect(revertRunChanges).toHaveBeenCalledWith("D:/alpha", "run-1", [
      { path: "a.ts", expectedDigest: "d-a" },
      { path: "b.ts", expectedDigest: "d-b" },
    ]));
    expect(await screen.findByRole("alert")).toHaveTextContent("未覆盖：文件 'a.ts' 已在别处被修改，请刷新后再处理。没有撤销任何文件。");
  });

  it("列表可以折叠，显示文件行数与合计，切换 focusPath 时定位到文件", async () => {
    const a = change({ path: "a.ts" });
    const b = change({ path: "b.ts", kind: "added", baseline: { present: false } });
    vi.mocked(listRunChanges).mockResolvedValue([a, b]);
    vi.mocked(readRunChange).mockImplementation(async (_, __, path) =>
      path === b.path ? content(b, "", "新文件\n") : content(a));
    const { rerender } = render(<TaskReviewPanel workspace="D:/alpha" runId="run-1" focusPath="b.ts" />);
    expect(await screen.findByText(line("新文件"))).toBeVisible();
    expect(screen.getByRole("button", { name: /b.ts/ })).toHaveAttribute("aria-current", "true");
    expect(await screen.findByText(counts("+3 −2"))).toBeVisible();
    expect(screen.getByText(counts("+1 −0"))).toBeVisible();
    expect(screen.getByText(counts("+2 −2"))).toBeVisible();
    fireEvent.click(screen.getByRole("button", { name: /改动文件/ }));
    expect(screen.queryByRole("button", { name: /b.ts/ })).toBeNull();
    rerender(<TaskReviewPanel workspace="D:/alpha" runId="run-1" focusPath="a.ts" focusKey={1} />);
    expect(await screen.findByText(line("line 2 Agent 一"))).toBeVisible();
    expect(screen.getByRole("button", { name: /a.ts/ })).toHaveAttribute("aria-current", "true");

    // 换到别的文件后再次点击同一个文件，仍会定位过去；账本里没有的文件不打断当前审阅
    fireEvent.click(screen.getByRole("button", { name: /b.ts/ }));
    rerender(<TaskReviewPanel workspace="D:/alpha" runId="run-1" focusPath="a.ts" focusKey={2} />);
    expect(screen.getByRole("button", { name: /a.ts/ })).toHaveAttribute("aria-current", "true");
    rerender(<TaskReviewPanel workspace="D:/alpha" runId="run-1" focusPath="missing.ts" focusKey={3} />);
    expect(screen.getByRole("button", { name: /a.ts/ })).toHaveAttribute("aria-current", "true");
  });

  it("部分撤销与整体保留的状态不同", async () => {
    vi.mocked(listRunChanges).mockResolvedValue([
      change({ path: "a.ts", state: "reviewed" }),
      change({ path: "b.ts", state: "reviewed", agent: { present: true, digest: "d-agent" } }),
    ]);
    vi.mocked(readRunChange).mockImplementation(async (_, __, path) => content(change({ path, state: "reviewed" })));
    render(<TaskReviewPanel workspace="D:/alpha" runId="run-partial" />);
    expect(await screen.findByRole("button", { name: "a.ts，已保留" })).toBeVisible();
    expect(screen.getByRole("button", { name: "b.ts，部分撤销" })).toBeVisible();
  });

  it("改动太大时不逐块显示，仍可整个文件处理", async () => {
    const entry = change();
    vi.mocked(listRunChanges).mockResolvedValue([entry]);
    const lines = (seed: number) => Array.from({ length: 12_000 }, (_, index) => `${(index * 7919 + seed) % 100_003}-${seed}`).join("\n");
    vi.mocked(readRunChange).mockResolvedValue(content(entry, lines(1), lines(2)));
    vi.mocked(keepRunChange).mockResolvedValue({ ok: true, change: { ...entry, state: "reviewed" } });
    render(<TaskReviewPanel workspace="D:/alpha" runId="run-huge" />);
    expect(await screen.findByText(/改动太大，没有逐块显示/, undefined, { timeout: 5000 })).toBeVisible();
    expect(screen.queryByRole("checkbox")).toBeNull();
    fireEvent.click(screen.getByRole("button", { name: "保留" }));
    await waitFor(() => expect(keepRunChange).toHaveBeenCalledOnce());
  });

  it("行数很多时分批显示", async () => {
    const entry = change();
    const before = Array.from({ length: 2400 }, (_, index) => `line ${index + 1}`);
    const after = before.map((text, index) => (index % 8 === 4 ? `${text} 改` : text));
    vi.mocked(listRunChanges).mockResolvedValue([entry]);
    vi.mocked(readRunChange).mockResolvedValue(content(entry, before.join("\n"), after.join("\n")));
    const { container } = render(<TaskReviewPanel workspace="D:/alpha" runId="run-long" />);
    expect(await screen.findByText("1/300")).toBeVisible();
    expect(container.querySelectorAll(".hunk-line")).toHaveLength(2000);
    // 页面上有几百个按钮，按名称查找按钮要逐个计算，按文字查找快得多
    fireEvent.click(screen.getByText("还有 400 行，继续显示"));
    expect(container.querySelectorAll(".hunk-line")).toHaveLength(2400);
  });

  it("按钮与键盘在块间跳转，重新打开保留换行偏好", async () => {
    vi.mocked(listRunChanges).mockResolvedValue([change()]);
    vi.mocked(readRunChange).mockResolvedValue(content(change()));
    const panel = <TaskReviewPanel workspace="D:/alpha" runId="run-1" />;
    const { unmount } = render(panel);
    const next = await screen.findByRole("button", { name: "下一个改动块" });
    fireEvent.click(next);
    expect(screen.getByText("2/2")).toBeVisible();
    fireEvent.keyDown(next, { key: "F7", shiftKey: true });
    expect(screen.getByText("1/2")).toBeVisible();
    fireEvent.keyDown(next, { key: "F7" });
    expect(screen.getByText("2/2")).toBeVisible();
    fireEvent.click(screen.getByRole("button", { name: "上一个改动块" }));
    expect(screen.getByText("1/2")).toBeVisible();
    const wrap = screen.getByRole("button", { name: "自动换行" });
    fireEvent.click(wrap);
    const pressed = wrap.getAttribute("aria-pressed");
    expect(pressed).toBe("true");
    unmount();
    render(panel);
    expect(await screen.findByRole("button", { name: "自动换行" })).toHaveAttribute("aria-pressed", pressed);
  });

  it("保留后跳过已处理文件，全部完成后明确提示", async () => {
    const entries = [change({ path: "a.ts" }), change({ path: "b.ts", state: "reverted" }), change({ path: "c.ts" })];
    vi.mocked(listRunChanges).mockImplementation(async () => [...entries]);
    vi.mocked(readRunChange).mockImplementation(async (_, __, path) => content(entries.find(e => e.path === path)!));
    vi.mocked(keepRunChange).mockImplementation(async (_, __, path) => {
      const index = entries.findIndex(e => e.path === path);
      const kept = change({ path, state: "reviewed" });
      entries[index] = kept;
      return { ok: true, change: kept };
    });
    render(<TaskReviewPanel workspace="D:/alpha" runId="run-1" />);
    const keep = await ready("保留");
    keep.focus();
    fireEvent.click(keep);
    await waitFor(() => expect(screen.getByRole("button", { name: /c.ts/ })).toHaveAttribute("aria-current", "true"));
    expect(await ready("保留")).toHaveFocus();
    fireEvent.click(keep);
    expect(await screen.findByText("全部文件已处理")).toBeVisible();
    expect(screen.getAllByText("已保留")).toHaveLength(2);
  });

  it("统计读取失败不影响当前文件，存在冲突时不报告完成", async () => {
    const entry = change({ state: "reviewed" });
    vi.mocked(listRunChanges).mockResolvedValue([entry, change({ path: "b.ts", state: "conflict" })]);
    vi.mocked(readRunChange).mockImplementation(async (_, __, path) =>
      path === entry.path ? content(entry) : { error: "不可读" });
    // 行数按运行与内容摘要缓存，这里用单独的运行
    render(<TaskReviewPanel workspace="D:/alpha" runId="run-unreadable" />);
    expect(await screen.findByText(line("line 2 Agent 一"))).toBeVisible();
    expect(await screen.findByText("无法统计")).toBeVisible();
    expect(screen.queryByText("全部文件已处理")).toBeNull();
  });

  it("没有改动时说明只显示本任务的改动", async () => {
    vi.mocked(listRunChanges).mockResolvedValue([]);
    render(<TaskReviewPanel workspace="D:/alpha" runId="run-1" />);
    expect(await screen.findByText("本次任务没有改动文件")).toBeInTheDocument();
  });
});
