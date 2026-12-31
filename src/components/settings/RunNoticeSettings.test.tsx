import { fireEvent, render, screen } from "@testing-library/react";
import { beforeEach, describe, expect, it } from "vitest";
import { runNoticesEnabled } from "../../services/run-notices";
import { RunNoticeSettings } from "./RunNoticeSettings";

describe("通知设置", () => {
  beforeEach(() => localStorage.clear());

  it("默认开启，关闭后保持关闭", () => {
    const { unmount } = render(<RunNoticeSettings locale="zh-CN" />);
    const toggle = screen.getByRole("switch", { name: "任务完成或等待审批时提醒" });
    expect(toggle).toBeChecked();
    fireEvent.click(toggle);
    expect(toggle).not.toBeChecked();
    expect(runNoticesEnabled()).toBe(false);
    unmount();

    render(<RunNoticeSettings locale="ja-JP" />);
    expect(screen.getByRole("switch", { name: "タスクの完了時と承認待ちのときに知らせる" })).not.toBeChecked();
  });
});
