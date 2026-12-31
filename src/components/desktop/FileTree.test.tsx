import { fireEvent, render, screen } from "@testing-library/react";
import { beforeEach, expect, it, vi } from "vitest";
import { listWorkspaceEntries } from "../../services/desktop-bridge";
import { FileTree } from "./FileTree";

vi.mock("../../services/desktop-bridge", () => ({ listWorkspaceEntries: vi.fn() }));

const tree: Record<string, { name: string; isDir: boolean }[]> = {
  "": [{ name: "src", isDir: true }, { name: "docs", isDir: true }, { name: "README.md", isDir: false }],
  src: [{ name: "app", isDir: true }, { name: "main.ts", isDir: false }],
  "src/app": [{ name: "router.ts", isDir: false }],
  docs: [{ name: "guide.md", isDir: false }],
};

beforeEach(() => {
  vi.mocked(listWorkspaceEntries).mockReset().mockImplementation(async (_workspace, dir) => tree[dir]);
});

it("从别处打开的文件会逐级展开目录并标为当前，之后仍可手动折叠", async () => {
  const props = { workspace: "D:/demo", onOpenFile: vi.fn() };
  const { rerender } = render(<FileTree {...props} activePath={null} />);
  await screen.findByText("README.md");
  expect(screen.queryByText("router.ts")).not.toBeInTheDocument();

  rerender(<FileTree {...props} activePath="src/app/router.ts" />);
  expect((await screen.findByText("router.ts")).closest("button")).toHaveClass("tree-row--active");
  expect(screen.queryByText("guide.md")).not.toBeInTheDocument();

  fireEvent.click(screen.getByTitle("src"));
  expect(screen.queryByText("router.ts")).not.toBeInTheDocument();
  rerender(<FileTree {...props} activePath="src/app/router.ts" />);
  expect(screen.queryByText("router.ts")).not.toBeInTheDocument();
});

it("提供引用回调时文件行上有引用按钮", async () => {
  const onReferenceFile = vi.fn();
  const onOpenFile = vi.fn();
  render(<FileTree workspace="D:/demo" onOpenFile={onOpenFile} onReferenceFile={onReferenceFile} />);
  fireEvent.click(await screen.findByRole("button", { name: "引用 README.md 到对话" }));
  expect(onReferenceFile).toHaveBeenCalledWith("README.md");
  expect(onOpenFile).not.toHaveBeenCalled();
});
