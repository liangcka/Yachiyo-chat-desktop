import { act, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { ChatClientError } from "../../services/chat-client";
import { readWorkspaceFile, type WorkspaceFileView } from "../../services/desktop-bridge";
import {
  cancelGitCommit, commitGit, listGitCommits, readCommitMaterial, readGitLineCounts, readGitState, readGitVersion,
  type GitCommitResult, type GitFile, type GitRepository,
} from "../../services/git-client";
import { emitWorkspaceFilesChanged, subscribeWorkspaceFilesChanged } from "../../services/workspace-events";
import type { AskModel } from "./CommitForm";
import { GitPanel, type GitPanelProps } from "./GitPanel";
import { useGitState } from "./use-git-state";

vi.mock("../../services/desktop-bridge", () => ({ readWorkspaceFile: vi.fn() }));
vi.mock("../../services/git-client", () => ({
  readGitState: vi.fn(), readGitLineCounts: vi.fn(), readGitVersion: vi.fn(), listGitCommits: vi.fn(),
  readCommitMaterial: vi.fn(), commitGit: vi.fn(), cancelGitCommit: vi.fn(),
}));

const COMMIT = { hash: "1234567890".repeat(4), shortHash: "1234567", author: "彩叶", time: 1_798_600_000, subject: "修复月相" };
const file = (path: string, extra: Partial<GitFile> = {}): GitFile => ({ path, conflict: false, nested: false, ...extra });
const text = (content: string): WorkspaceFileView => ({ present: true, content, lossless: true, bom: false });

function repository(files: GitFile[], extra: Partial<GitRepository> = {}): GitRepository {
  return { kind: "ready", branch: "main", head: COMMIT.hash, upstream: "origin/main", ahead: 2, behind: 0, operation: null, files, omitted: 0, stagedElsewhere: 0, ...extra };
}

type PanelProps = Omit<GitPanelProps, "git">;

/** 与布局一样，由外层读取仓库状态 */
function Panel(props: PanelProps) {
  return <GitPanel {...props} git={useGitState(props.workspace)} />;
}

let workspaces = 0;
/** 草稿按项目保存在组件之外，每个用例用不同的项目 */
function show(props: Partial<PanelProps> = {}) {
  const workspace = props.workspace ?? `D:/project-${++workspaces}`;
  return { workspace, ...render(<Panel workspace={workspace} resolvedTheme="dark" ask={() => vi.fn()} {...props} />) };
}

const message = () => screen.getByRole<HTMLTextAreaElement>("textbox", { name: "提交说明" });
const write = (value: string) => fireEvent.change(message(), { target: { value } });
const pick = (path: string) => screen.getByRole("checkbox", { name: `提交 ${path}` });

describe("工作区 Git", () => {
  beforeEach(() => {
    vi.resetAllMocks();
    vi.mocked(readGitLineCounts).mockResolvedValue([]);
    vi.mocked(listGitCommits).mockResolvedValue([COMMIT]);
    vi.mocked(readGitVersion).mockResolvedValue(text("一\n二\n"));
    vi.mocked(readWorkspaceFile).mockResolvedValue(text("一\n三\n"));
  });

  it("勾选文件并提交，成功后清空说明并通知其他面板", async () => {
    vi.mocked(readGitState).mockResolvedValue(repository([file("src/a.ts", { unstaged: "modified" }), file("src/b.ts", { unstaged: "untracked" })]));
    vi.mocked(commitGit).mockResolvedValue({ status: "committed", commit: COMMIT });
    const changed = vi.fn();
    const unsubscribe = subscribeWorkspaceFilesChanged(changed);
    const { workspace } = show();

    fireEvent.click(await screen.findByRole("checkbox", { name: "提交 src/b.ts" }));
    expect(screen.getByRole("button", { name: "提交 1 个文件" })).toBeDisabled();
    write("修复月相");
    fireEvent.keyDown(message(), { key: "Enter", ctrlKey: true });

    expect(await screen.findByText("1234567")).toBeInTheDocument();
    expect(commitGit).toHaveBeenCalledExactlyOnceWith(workspace, { staged: [], worktree: ["src/a.ts"] }, "修复月相", expect.any(String));
    expect(message().value).toBe("");
    expect(changed).toHaveBeenCalledWith({ workspace });
    // 提交后回到默认选择
    await waitFor(() => expect(pick("src/b.ts")).toBeChecked());
    unsubscribe();
  });

  it("输入法选词时的 Enter 不会提交", async () => {
    vi.mocked(readGitState).mockResolvedValue(repository([file("a.ts", { unstaged: "modified" })]));
    show();
    await screen.findByRole("checkbox", { name: "提交 a.ts" });
    write("修复");
    fireEvent.keyDown(message(), { key: "Enter", ctrlKey: true, isComposing: true });
    expect(commitGit).not.toHaveBeenCalled();
  });

  it("已有暂存内容时默认只提交暂存的部分，分组可以一次全选", async () => {
    vi.mocked(readGitState).mockResolvedValue(repository([
      file("a.ts", { staged: "modified", unstaged: "modified" }), file("b.ts", { unstaged: "modified" }),
    ]));
    show();
    const unstaged = await screen.findByRole("region", { name: "未暂存" });
    expect(within(screen.getByRole("region", { name: "已暂存" })).getByRole("checkbox", { name: "提交 a.ts" })).toBeChecked();
    const all = within(unstaged).getByRole<HTMLInputElement>("checkbox", { name: "选择全部未暂存的文件" });
    expect(all).not.toBeChecked();

    fireEvent.click(within(unstaged).getByRole("checkbox", { name: "提交 b.ts" }));
    expect(all.indeterminate).toBe(true);
    fireEvent.click(all);
    expect(all).toBeChecked();
    expect(screen.getByRole("button", { name: "提交 2 个文件" })).toBeInTheDocument();
  });

  it("钩子没有通过时保留说明，并可以把输出交给 Agent", async () => {
    vi.mocked(readGitState).mockResolvedValue(repository([file("a.ts", { unstaged: "modified" })]));
    vi.mocked(commitGit).mockResolvedValue({ status: "rejected", reason: "hook", output: "eslint: 2 个错误\n" });
    const onAskAgent = vi.fn();
    show({ onAskAgent });
    await screen.findByRole("checkbox", { name: "提交 a.ts" });
    write("调整");
    fireEvent.click(screen.getByRole("button", { name: "提交 1 个文件" }));

    expect(await screen.findByText("提交钩子没有通过，没有生成提交。")).toBeInTheDocument();
    expect(message().value).toBe("调整");
    fireEvent.click(screen.getByRole("button", { name: "交给 Agent 修复" }));
    expect(onAskAgent).toHaveBeenCalledExactlyOnceWith(expect.stringContaining("eslint: 2 个错误"));
  });

  it("没有设置用户名时给出可以直接照抄的命令", async () => {
    vi.mocked(readGitState).mockResolvedValue(repository([file("a.ts", { unstaged: "modified" })]));
    vi.mocked(commitGit).mockResolvedValue({ status: "rejected", reason: "identity", output: "fatal: unable to auto-detect email address" });
    show();
    await screen.findByRole("checkbox", { name: "提交 a.ts" });
    write("调整");
    fireEvent.click(screen.getByRole("button", { name: "提交 1 个文件" }));
    expect(await screen.findByText(/git config --global user\.name/)).toBeInTheDocument();
  });

  it("提交期间离开再回来，仍能看到进度并中止", async () => {
    vi.mocked(readGitState).mockResolvedValue(repository([file("a.ts", { unstaged: "modified" })]));
    let finish: (result: GitCommitResult) => void = () => undefined;
    vi.mocked(commitGit).mockImplementation(() => new Promise((resolve) => { finish = resolve; }));
    const first = show();
    await screen.findByRole("checkbox", { name: "提交 a.ts" });
    write("调整");
    fireEvent.click(screen.getByRole("button", { name: "提交 1 个文件" }));
    first.unmount();

    show({ workspace: first.workspace });
    fireEvent.click(await screen.findByRole("button", { name: "中止提交" }));
    expect(cancelGitCommit).toHaveBeenCalledExactlyOnceWith(vi.mocked(commitGit).mock.calls[0]![3]);
    expect(message()).toHaveAttribute("readonly");
    await act(async () => finish({ status: "rejected", reason: "cancelled", output: "" }));
    expect(screen.getByText("已中止，没有生成提交。")).toBeInTheDocument();
    expect(message().value).toBe("调整");
  });

  it("由模型撰写说明，不发送密钥文件的内容，可以恢复原来的草稿", async () => {
    vi.mocked(readGitState).mockResolvedValue(repository([file("a.ts", { unstaged: "modified" }), file(".env", { unstaged: "modified" })]));
    vi.mocked(readCommitMaterial).mockResolvedValue({ summary: "M\ta.ts", diff: "-二\n+三", truncated: false, recent: ["旧的提交"] });
    const send = vi.fn<ReturnType<AskModel>>(async (_, { onDelta }) => { onDelta("```\n修正第二行"); onDelta("\n```"); });
    const { workspace } = show({ ask: () => send });
    await screen.findByRole("checkbox", { name: "提交 a.ts" });
    write("改一下");
    fireEvent.click(screen.getByRole("button", { name: "生成说明" }));

    await waitFor(() => expect(message().value).toBe("修正第二行"));
    expect(readCommitMaterial).toHaveBeenCalledExactlyOnceWith(workspace, { staged: [], worktree: ["a.ts", ".env"] }, [".env"]);
    expect(send.mock.calls[0]![0]).toContain("改一下");
    fireEvent.click(await screen.findByRole("button", { name: "恢复我写的内容" }));
    expect(message().value).toBe("改一下");
  });

  it("重命名的密钥文件按旧名字识别；点击时就定下模型，准备差异期间停止则不再发送", async () => {
    vi.mocked(readGitState).mockResolvedValue(repository([file("env.sample", { staged: "renamed", originalPath: ".env" })]));
    let prepared!: (material: Awaited<ReturnType<typeof readCommitMaterial>>) => void;
    vi.mocked(readCommitMaterial).mockReturnValue(new Promise((resolve) => { prepared = resolve; }));
    const send = vi.fn<ReturnType<AskModel>>();
    const ask = vi.fn<AskModel>(() => send);
    const { workspace } = show({ ask });
    fireEvent.click(await screen.findByRole("button", { name: "生成说明" }));
    expect(ask).toHaveBeenCalledOnce();
    expect(readCommitMaterial).toHaveBeenCalledExactlyOnceWith(workspace, { staged: ["env.sample", ".env"], worktree: [] }, [".env"]);

    fireEvent.click(screen.getByRole("button", { name: "停止生成" }));
    await act(async () => prepared({ summary: "", diff: "", truncated: false, recent: [] }));
    expect(send).not.toHaveBeenCalled();
    expect(screen.getByRole("button", { name: "生成说明" })).toBeEnabled();
  });

  it("模型请求失败时恢复草稿并说明原因", async () => {
    vi.mocked(readGitState).mockResolvedValue(repository([file("a.ts", { unstaged: "modified" })]));
    vi.mocked(readCommitMaterial).mockResolvedValue({ summary: "", diff: "", truncated: false, recent: [] });
    show({
      ask: () => async (_, { onDelta }) => {
        onDelta("修");
        throw new ChatClientError("PROVIDER_ERROR", undefined, "上游返回错误 402 Payment Required：Insufficient Balance");
      },
    });
    await screen.findByRole("checkbox", { name: "提交 a.ts" });
    write("改一下");
    fireEvent.click(screen.getByRole("button", { name: "生成说明" }));
    expect(await screen.findByText(/余额或可用额度不足/)).toBeInTheDocument();
    expect(message().value).toBe("改一下");
  });

  it("没有配置模型时不能生成说明，但可以手写提交", async () => {
    vi.mocked(readGitState).mockResolvedValue(repository([file("a.ts", { unstaged: "modified" })]));
    show({ ask: undefined });
    const button = await screen.findByRole("button", { name: "生成说明" });
    expect(button).toBeDisabled();
    expect(button).toHaveAttribute("title", "先在设置里配置模型，才能生成说明");
    write("调整");
    expect(screen.getByRole("button", { name: "提交 1 个文件" })).toBeEnabled();
  });

  it("合并进行到一半时说明原因并禁止提交", async () => {
    vi.mocked(readGitState).mockResolvedValue(repository([file("a.ts", { conflict: true }), file("b.ts", { staged: "modified" })], { operation: "merge" }));
    show();
    expect(await screen.findByText("合并进行到一半，请在终端里完成或中止后再提交。")).toBeInTheDocument();
    write("合并");
    expect(screen.getByRole("button", { name: "提交 1 个文件" })).toBeDisabled();
    expect(within(screen.getByRole("region", { name: "冲突" })).queryByRole("checkbox")).toBeNull();
  });

  it("从任务审阅带来文件时只勾选它们", async () => {
    vi.mocked(readGitState).mockResolvedValue(repository([file("a.ts", { staged: "modified" }), file("b.ts", { unstaged: "modified" })]));
    const { rerender, workspace } = show({ preset: { paths: ["b.ts"], key: 1 } });
    await screen.findByRole("checkbox", { name: "提交 b.ts" });
    expect(pick("b.ts")).toBeChecked();
    expect(pick("a.ts")).not.toBeChecked();
    rerender(<Panel workspace={workspace} resolvedTheme="dark" preset={{ paths: ["a.ts"], key: 2 }} />);
    expect(pick("a.ts")).toBeChecked();
    expect(pick("b.ts")).not.toBeChecked();
  });

  it("换行符不同不算逐行改动", async () => {
    vi.mocked(readGitState).mockResolvedValue(repository([file("a.ts", { unstaged: "modified" })]));
    vi.mocked(readGitVersion).mockResolvedValue(text("一\n二\n"));
    vi.mocked(readWorkspaceFile).mockResolvedValue(text("一\r\n二\r\n"));
    show();
    expect(await screen.findByText("只有换行符不同，文字没有变化。")).toBeInTheDocument();
  });

  it("项目里的文件变化后重新读取，其他项目的变化不触发", async () => {
    vi.mocked(readGitState).mockResolvedValue(repository([file("a.ts", { unstaged: "modified" })]));
    const { workspace } = show();
    await screen.findByRole("checkbox", { name: "提交 a.ts" });
    act(() => emitWorkspaceFilesChanged({ workspace: "D:/other" }));
    expect(readGitState).toHaveBeenCalledTimes(1);
    vi.mocked(readGitState).mockResolvedValue(repository([]));
    act(() => emitWorkspaceFilesChanged({ workspace }));
    expect(await screen.findByText("没有未提交的改动")).toBeInTheDocument();
    expect(screen.getByText("修复月相")).toBeInTheDocument();
    expect(screen.getByText("有 2 个提交还没有推送")).toBeInTheDocument();
  });

  it("不是仓库、没有安装 Git 与读取失败是不同的提示", async () => {
    vi.mocked(readGitState).mockResolvedValueOnce({ kind: "notRepository" }).mockResolvedValueOnce({ kind: "gitMissing" }).mockResolvedValueOnce({ error: "fatal: 索引损坏" });
    show();
    expect(await screen.findByText("这个项目还没有使用 Git")).toBeInTheDocument();
    fireEvent.click(screen.getByRole("button", { name: "重新读取" }));
    expect(await screen.findByText("没有找到 Git")).toBeInTheDocument();
    fireEvent.click(screen.getByRole("button", { name: "重新读取" }));
    expect(await screen.findByText("fatal: 索引损坏")).toBeInTheDocument();
  });
});
