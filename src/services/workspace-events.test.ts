import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { queueWorkspaceFilesChanged, refreshOnWindowFocus, subscribeWorkspaceFilesChanged, type WorkspaceFilesChanged } from "./workspace-events";

let events: WorkspaceFilesChanged[];
let unsubscribe: () => void;

beforeEach(() => {
  vi.useFakeTimers();
  events = [];
  unsubscribe = subscribeWorkspaceFilesChanged((event) => events.push(event));
});
afterEach(() => {
  unsubscribe();
  vi.useRealTimers();
});

it("短时间内的多次写入合并成一次通知，不同工作区各自通知", () => {
  queueWorkspaceFilesChanged({ workspace: "D:/alpha", paths: ["a.ts"] });
  queueWorkspaceFilesChanged({ workspace: "D:/alpha", paths: ["b.ts", "a.ts"] });
  queueWorkspaceFilesChanged({ workspace: "D:/beta", paths: ["c.ts"] });
  expect(events).toEqual([]);
  vi.runAllTimers();
  expect(events).toEqual([{ workspace: "D:/alpha", paths: ["a.ts", "b.ts"] }, { workspace: "D:/beta", paths: ["c.ts"] }]);
});

it("只要有一次可能改动整个工作区，合并后就不再限定路径，且不影响下一次通知", () => {
  queueWorkspaceFilesChanged({ workspace: "D:/alpha", paths: ["a.ts"] });
  queueWorkspaceFilesChanged({ workspace: "D:/alpha" });
  queueWorkspaceFilesChanged({ workspace: "D:/alpha", paths: ["b.ts"] });
  vi.runAllTimers();
  queueWorkspaceFilesChanged({ workspace: "D:/alpha", paths: ["c.ts"] });
  vi.runAllTimers();
  expect(events).toEqual([{ workspace: "D:/alpha" }, { workspace: "D:/alpha", paths: ["c.ts"] }]);
});

it("窗口重新获得焦点时刷新整个工作区，短时间内的多次焦点变化只刷新一次", () => {
  const stop = refreshOnWindowFocus("D:/alpha");
  const focus = () => window.dispatchEvent(new Event("focus"));
  focus();
  expect(events).toEqual([]);
  vi.advanceTimersByTime(5000);
  focus();
  focus();
  expect(events).toEqual([{ workspace: "D:/alpha" }]);
  stop();
  vi.advanceTimersByTime(5000);
  focus();
  expect(events).toHaveLength(1);
});
