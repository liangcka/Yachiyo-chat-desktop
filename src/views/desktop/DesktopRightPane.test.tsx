import { act, fireEvent, render, screen } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";
import type { ChatMessage } from "../../domain/chat";
import { copyFor } from "../../i18n/messages";
import { projectManager } from "../../services/project-manager";
import type { SharedViewProps } from "../layout-types";
import { DesktopRightPane } from "./DesktopRightPane";

vi.mock("../../services/app-platform", async (importOriginal) => ({
  ...(await importOriginal<typeof import("../../services/app-platform")>()),
  isDesktopApp: () => true,
}));
vi.mock("../../services/desktop-bridge", async (importOriginal) => ({
  ...(await importOriginal<typeof import("../../services/desktop-bridge")>()),
  setDesktopWorkspaceRoot: vi.fn(async (path: string) => ({ ok: true, path: path || null })),
}));
vi.mock("../../components/editor/TaskReviewPanel", () => ({
  TaskReviewPanel: ({ onCommit }: { onCommit?: (paths: readonly string[]) => void }) => (
    <button type="button" onClick={() => onCommit?.(["README.md"])}>提交这些改动</button>
  ),
}));
vi.mock("../../components/git/GitPanel", () => ({
  GitPanel: ({ workspace, preset }: { workspace: string; preset?: { paths: readonly string[] } }) => (
    <output>{workspace}：{preset?.paths.join("、") ?? "默认选择"}</output>
  ),
}));

const message: ChatMessage = {
  id: "a1", conversationId: "c1", role: "assistant", status: "complete", text: "改好了", createdAt: 1,
  run: { id: "run-1", workspace: "D:/alpha", executionMode: "confirm", startedAt: 1 },
  toolSteps: [{ id: "w1", name: "write_file", argumentsJson: JSON.stringify({ path: "README.md" }), result: { output: "", isError: false, durationMs: 1 } }],
};

describe("右侧面板的提交勾选", () => {
  beforeEach(async () => { await projectManager.switchProject("D:/alpha"); });

  it("从任务转去提交时勾选的文件只用于那个项目，换到别的项目后回到默认选择", async () => {
    const shared = { controller: { locale: "zh-CN", messages: [message] }, copy: copyFor("zh-CN") } as unknown as SharedViewProps;
    render(
      <DesktopRightPane activeTab="review" git={{ snapshot: undefined, reload: vi.fn() } as never} shared={shared} onClose={vi.fn()} onSelectTab={vi.fn()} />,
    );
    fireEvent.click(await screen.findByRole("button", { name: "提交这些改动" }));
    expect(await screen.findByText("D:/alpha：README.md")).toBeInTheDocument();
    await act(async () => { await projectManager.switchProject("D:/beta"); });
    expect(await screen.findByText("D:/beta：默认选择")).toBeInTheDocument();
  });
});
