import { describe, expect, it } from "vitest";
import type { GitFile, GitRepository } from "../../services/git-client";
import { countFiles, looksSecret, NO_PICKS, pickedRows, togglePicks, toRows, toSelection } from "./git-rows";

const file = (path: string, extra: Partial<GitFile> = {}): GitFile => ({ path, conflict: false, nested: false, ...extra });

const repository = (files: GitFile[], extra: Partial<GitRepository> = {}): GitRepository => ({
  kind: "ready", branch: "main", head: "a".repeat(40), upstream: null, ahead: null, behind: null, operation: null, files, omitted: 0, stagedElsewhere: 0, ...extra,
});

function picked(state: GitRepository, picks = NO_PICKS): string[] {
  return [...pickedRows(state, toRows(state.files), picks)];
}

describe("默认选择哪些改动", () => {
  it("已有暂存内容时只选暂存的部分", () => {
    const state = repository([file("a.ts", { staged: "modified", unstaged: "modified" }), file("b.ts", { unstaged: "modified" })]);
    expect(picked(state)).toEqual(["staged:a.ts"]);
  });

  it("没有暂存内容时选中全部，可能存有密钥的新文件除外", () => {
    const state = repository([
      file("a.ts", { unstaged: "modified" }), file("new.ts", { unstaged: "untracked" }), file("config/.env.local", { unstaged: "untracked" }),
      // 已经在版本库里的文件由用户决定过
      file("dev.pem", { unstaged: "modified" }),
    ]);
    expect(picked(state)).toEqual(["unstaged:a.ts", "unstaged:new.ts", "unstaged:dev.pem"]);
  });

  it("文件多到列不全时不选新文件", () => {
    const state = repository([file("a.ts", { unstaged: "modified" }), file("node_modules/x.js", { unstaged: "untracked" })], { omitted: 5000 });
    expect(picked(state)).toEqual(["unstaged:a.ts"]);
  });

  it("冲突与嵌套仓库始终不能选", () => {
    const state = repository([file("both.ts", { conflict: true }), file("vendor/lib", { unstaged: "modified", nested: true })]);
    const all = togglePicks(NO_PICKS, toRows(state.files), true);
    expect(picked(state, all)).toEqual([]);
  });

  it("从任务审阅带来文件时只选它们", () => {
    const state = repository([file("a.ts", { staged: "modified" }), file("b.ts", { unstaged: "modified" }), file("new.ts", { staged: "renamed", originalPath: "old.ts" })]);
    expect(picked(state, { paths: new Set(["b.ts", "old.ts"]), overrides: new Map() })).toEqual(["staged:new.ts", "unstaged:b.ts"]);
  });
});

describe("同一文件的两部分", () => {
  const state = repository([file("a.ts", { staged: "modified", unstaged: "modified" })]);
  const rows = toRows(state.files);
  const [staged, unstaged] = rows;

  it("选工作区版本时一并选中暂存的部分", () => {
    const picks = togglePicks(togglePicks(NO_PICKS, [staged!], false), [unstaged!], true);
    expect(picked(state, picks)).toEqual(["unstaged:a.ts", "staged:a.ts"]);
  });

  it("取消暂存的部分时工作区版本也取消", () => {
    const both = togglePicks(NO_PICKS, [unstaged!], true);
    expect(picked(state, togglePicks(both, [staged!], false))).toEqual([]);
  });

  it("只按一个文件计数", () => {
    expect(countFiles(rows, new Set(rows.map((row) => row.key)))).toBe(1);
  });
});

it("重命名要同时带上新旧路径，未选的文件不出现", () => {
  const rows = toRows([file("new.ts", { staged: "renamed", originalPath: "old.ts" }), file("b.ts", { unstaged: "untracked" }), file("c.ts", { unstaged: "modified" })]);
  expect(toSelection(rows, new Set(["staged:new.ts", "unstaged:b.ts"]))).toEqual({ staged: ["new.ts", "old.ts"], worktree: ["b.ts"] });
});

it("按文件名识别密钥文件，示例文件除外", () => {
  for (const path of [".env", "app/.env.production", "certs/server.key", "id_ed25519", "credentials.json", "release.keystore", ".npmrc"]) expect(looksSecret(path), path).toBe(true);
  for (const path of [".env.example", "config/.env.sample", "src/keyboard.ts", "environment.ts", "id_rsa.pub", "monkey"]) expect(looksSecret(path), path).toBe(false);
});
