import { GitBranch } from "lucide-react";
import { useLocale } from "../../i18n/locale-context";
import { branchName } from "./git-rows";
import type { GitSnapshot } from "./use-git-state";
import "./branch-badge.css";

/** 顶栏里的当前分支与未提交的文件数，点击打开工作区 Git。不是仓库时不显示 */
export function BranchBadge({ snapshot, onOpen }: { snapshot: GitSnapshot | undefined; onOpen: () => void }) {
  const ja = useLocale() === "ja-JP";
  const state = snapshot?.state;
  if (state === undefined || "error" in state || state.kind !== "ready") return null;
  const files = state.files.length + state.omitted;
  const name = branchName(state, ja);
  const label = ja
    ? `ブランチ ${name}、${files > 0 ? `未コミットのファイル ${files} 件` : "未コミットの変更なし"}。クリックでワークスペース Git を開く`
    : `分支 ${name}，${files > 0 ? `${files} 个文件还没有提交` : "没有未提交的改动"}。点击打开工作区 Git`;
  return (
    <button type="button" className="branch-badge" aria-label={label} title={label} onClick={onOpen}>
      <GitBranch aria-hidden="true" size={12} />
      <span className="branch-badge__name">{name}</span>
      {files > 0 ? <span className="branch-badge__count">{files > 999 ? "999+" : files}</span> : null}
    </button>
  );
}
