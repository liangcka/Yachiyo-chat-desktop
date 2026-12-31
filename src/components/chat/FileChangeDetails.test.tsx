import { fireEvent, render, screen, waitFor } from "@testing-library/react";
import { describe, expect, it, vi } from "vitest";
import type { AgentRunRecord } from "../../domain/chat";
import { listRunChanges, readRunChange, type RunFileChange } from "../../services/desktop-bridge";
import { FileChangeSummary } from "./FileChangeSummary";
import { OpenReviewContext } from "./review-context";

vi.mock("../../services/desktop-bridge", () => ({ listRunChanges: vi.fn(), readRunChange: vi.fn() }));

const run: AgentRunRecord = { id: "run", workspace: "D:/app", executionMode: "confirm", startedAt: 1 };
function change(path: string): RunFileChange {
  return {
    path, state: "agent", source: "file_tool", kind: "modified", calls: [],
    baseline: { present: true }, agent: { present: true }, current: { present: true },
  };
}
function view(content: string) {
  return { content, present: true, lossless: true, bom: false };
}

describe("改动行数与文件审阅", () => {
  it("分别计算每个文件的增删行数并显示总数", async () => {
    vi.mocked(listRunChanges).mockResolvedValue([change("a.ts"), change("b.ts")]);
    vi.mocked(readRunChange).mockImplementation(async (_, __, path) => ({
      change: change(path), baseline: view("a\nb\nc"), current: view(path === "a.ts" ? "a\nd\ne\nc" : "x\nc"),
    }));
    render(<FileChangeSummary paths={[]} locale="zh-CN" run={run} settled />);
    const card = await screen.findByRole("region");
    await waitFor(() => expect(card).toHaveTextContent(/\+3\s*−3/u));
    expect(screen.getByText("a.ts").closest("li")).toHaveTextContent(/\+2\s*−1/u);
    expect(screen.getByText("b.ts").closest("li")).toHaveTextContent(/\+1\s*−2/u);
  });

  it("长路径保留文件名，按原始完整路径打开该轮审阅", async () => {
    const path = "src/" + "directory/".repeat(12) + "notes.ts";
    vi.mocked(listRunChanges).mockResolvedValue([change(path)]);
    vi.mocked(readRunChange).mockResolvedValue({ error: "文件不可读" });
    const open = vi.fn();
    render(<OpenReviewContext.Provider value={open}>
      <FileChangeSummary paths={[]} locale="ja-JP" run={run} settled />
    </OpenReviewContext.Provider>);
    fireEvent.click(await screen.findByRole("button", { name: /notes\.ts/u }));
    expect(open).toHaveBeenCalledWith({ runId: run.id, workspace: run.workspace, path });
  });

  it("读取失败和超大文本不显示虚假的零行或不完整的合计", async () => {
    vi.mocked(listRunChanges).mockResolvedValue([change("missing"), change("large"), change("small")]);
    vi.mocked(readRunChange).mockImplementation(async (_, __, path) => path === "missing" ? { error: "文件不可读" } : {
      change: change(path), baseline: view("old"), current: view(path === "large" ? "x".repeat(2_000_000) : "new"),
    });
    render(<FileChangeSummary paths={[]} locale="zh-CN" run={run} settled />);
    const card = await screen.findByRole("region");
    await waitFor(() => expect(screen.getByText("small").closest("li")).toHaveTextContent(/\+1\s*−1/u));
    expect(card.textContent?.match(/[+−]\d+/gu)).toEqual(["+1", "−1"]);
  });

  it("大批文件直接显示清单，不逐份读取正文", async () => {
    vi.mocked(readRunChange).mockReset().mockResolvedValue({ error: "不可用" });
    vi.mocked(listRunChanges).mockResolvedValue(Array.from({ length: 150 }, (_, i) => change(i + ".ts")));
    render(<FileChangeSummary paths={[]} locale="zh-CN" run={run} settled />);
    expect(await screen.findByText("149.ts")).toBeVisible();
    expect(readRunChange).not.toHaveBeenCalled();
  });
});
