import { AlertTriangle, ArrowDown, ArrowUp, GitBranch, Info, Loader2 } from "lucide-react";
import { useMemo, useState, type ReactNode } from "react";
import { useLocale } from "../../i18n/locale-context";
import type { GitCommit, GitRepository } from "../../services/git-client";
import { MoonPhase } from "../brand/MoonPhase";
import type { LineCount } from "../editor/diff-merge";
import { LineCounts } from "../editor/LineCounts";
import "../editor/task-review.css";
import { CommitForm, CommitNoticeView, type AskModel } from "./CommitForm";
import { useCommitSession } from "./commit-session";
import { GitDiff } from "./GitDiff";
import { GitFileList } from "./GitFileList";
import { branchName, countFiles, looksSecret, NO_PICKS, pickedRows, rowPaths, togglePicks, toRows, toSelection, type GitPicks, type GitRow } from "./git-rows";
import { useGitDetails, type GitStatus } from "./use-git-state";
import "./git-panel.css";

export interface GitPanelProps {
  /** 切换项目时由父组件以 key 重新挂载 */
  workspace: string;
  git: GitStatus;
  resolvedTheme: "light" | "dark";
  /** 从任务审阅带来的文件：只勾选它们；key 变化即重新应用 */
  preset?: { readonly paths: readonly string[]; readonly key: number };
  /** 没有配置模型时缺省 */
  ask?: AskModel;
  /** 把文字放进对话输入框 */
  onAskAgent?: (text: string) => void;
  onOpenFile?: (path: string) => void;
}

function totalCount(rows: readonly GitRow[], counts: ReadonlyMap<string, LineCount | null>): LineCount | undefined {
  let added = 0;
  let removed = 0;
  for (const row of rows) {
    const count = counts.get(row.key);
    // 有一个还不知道就不显示合计，避免给出偏小的数字
    if (count === undefined) return undefined;
    added += count?.added ?? 0;
    removed += count?.removed ?? 0;
  }
  return { added, removed };
}

const presetPicks = (preset: GitPanelProps["preset"]): GitPicks => (preset === undefined ? NO_PICKS : { paths: new Set(preset.paths), overrides: new Map() });

/** 工作区的 Git：查看相对暂存区与 HEAD 的差异，选择文件并提交 */
export function GitPanel({ workspace, git: { snapshot, reload }, resolvedTheme, preset, ask, onAskAgent, onOpenFile }: GitPanelProps) {
  const locale = useLocale();
  const ja = locale === "ja-JP";
  const t = (zh: string, jp: string) => (ja ? jp : zh);
  const details = useGitDetails(snapshot);
  const [session, update] = useCommitSession(workspace);
  const [picks, setPicks] = useState(() => presetPicks(preset));
  const [selectedKey, setSelectedKey] = useState<string>();
  const [handledPreset, setHandledPreset] = useState(preset?.key);
  if (preset?.key !== handledPreset) {
    setHandledPreset(preset?.key);
    setPicks(presetPicks(preset));
  }

  const state = snapshot?.state;
  const repository = state !== undefined && !("error" in state) && state.kind === "ready" ? state : undefined;
  const rows = useMemo(() => toRows(repository?.files ?? []), [repository]);
  const picked = useMemo(() => (repository === undefined ? new Set<string>() : pickedRows(repository, rows, picks)), [repository, rows, picks]);
  const selection = useMemo(() => toSelection(rows, picked), [rows, picked]);
  const label = t("工作区 Git", "ワークスペース Git");

  if (snapshot === undefined || state === undefined) {
    return <section className="review-panel" aria-label={label} aria-busy="true"><div className="review-content__loading task-review__loading"><Loader2 size={16} className="review-spin" /></div></section>;
  }
  if (repository === undefined) {
    const [title, detail] = "error" in state
      ? [t("读取不到仓库状态", "リポジトリの状態を読み込めません"), <pre key="error">{state.error}</pre>]
      : state.kind === "gitMissing"
        ? [t("没有找到 Git", "Git が見つかりません"), t("安装 Git 并重新启动应用后，可以在这里查看改动与提交。", "Git をインストールしてアプリを再起動すると、ここで変更の確認とコミットができます。")]
        : [t("这个项目还没有使用 Git", "このプロジェクトは Git を使っていません"), <>{t("需要保留版本记录时，在终端里运行 ", "履歴を残すには、ターミナルで ")}<code>git init</code>{t("，再回到这里提交。", " を実行してからここに戻ってください。")}</>];
    return (
      <section className="review-panel review-panel--empty git-panel" aria-label={label}>
        <div className="review-empty-state">
          <GitBranch size={32} className="review-empty-icon" />
          <h3 className="review-empty-title">{title}</h3>
          <div className="review-empty-desc">{detail}</div>
          <button type="button" className="review-ghost-btn" onClick={reload}>{t("重新读取", "再読み込み")}</button>
        </div>
      </section>
    );
  }

  const files = repository.files.length + repository.omitted;
  const row = rows.find((candidate) => candidate.key === selectedKey) ?? rows[0];
  const operation = repository.operation === null ? undefined : {
    merge: t("合并", "マージ"), rebase: t("变基", "リベース"), cherry_pick: t("拣选", "チェリーピック"), revert: t("还原提交", "リバート"),
  }[repository.operation];
  const notice = session.notice === undefined ? null : (
    <CommitNoticeView
      notice={session.notice}
      onDismiss={() => update({ notice: undefined })}
      onRestoreDraft={(message) => update({ message, notice: undefined })}
      onAskAgent={onAskAgent}
      ja={ja}
    />
  );

  return (
    <section className="review-panel task-review git-panel" aria-label={label}>
      <div className="task-review__summary git-head">
        <Branch repository={repository} ja={ja} />
        {files > 0 ? <span className="git-head__files">{t(`${files} 个文件`, `${files} ファイル`)}</span> : null}
        <LineCounts count={totalCount(rows, details.counts)} ja={ja} />
      </div>
      {operation === undefined ? null : (
        <Strip tone="warning">{t(`${operation}进行到一半，请在终端里完成或中止后再提交。`, `${operation}の途中です。ターミナルで完了または中止してからコミットしてください。`)}</Strip>
      )}
      {repository.omitted > 0 ? (
        <Strip>{t(`改动太多，只列出前 ${repository.files.length} 个文件。通常是漏掉了 .gitignore，新文件默认不提交。`, `変更が多すぎるため、最初の ${repository.files.length} ファイルだけを表示しています。.gitignore の不足が考えられるため、新規ファイルは既定でコミットしません。`)}</Strip>
      ) : null}
      {repository.stagedElsewhere > 0 ? (
        <Strip>{t(`仓库的其他目录里还有 ${repository.stagedElsewhere} 个已暂存的文件，不会包含在这里的提交中。`, `リポジトリの別のフォルダーにステージ済みのファイルが ${repository.stagedElsewhere} 個あります。ここでのコミットには含まれません。`)}</Strip>
      ) : null}
      {row === undefined ? (
        <CleanTree repository={repository} commits={details.commits} ja={ja} />
      ) : (
        <div className="task-review__body" data-files="open">
          <GitFileList
            rows={rows}
            picked={picked}
            current={row.key}
            counts={details.counts}
            locked={session.task !== undefined}
            ja={ja}
            onSelect={setSelectedKey}
            onPick={(changed, checked) => setPicks((value) => togglePicks(value, changed, checked))}
          />
          <GitDiff
            workspace={workspace}
            row={row}
            version={snapshot.version}
            count={details.counts.get(row.key)}
            resolvedTheme={resolvedTheme}
            ja={ja}
            onOpenFile={onOpenFile}
          />
        </div>
      )}
      {/* 提示夹在差异与提交区之间，出现时不会移动下面的按钮 */}
      {notice}
      {row === undefined ? null : (
        <CommitForm
          workspace={workspace}
          session={session}
          update={update}
          selection={selection}
          fileCount={countFiles(rows, picked)}
          hidden={rows.flatMap(rowPaths).filter(looksSecret)}
          blocked={operation === undefined ? undefined : t(`${operation}进行中`, `${operation}中`)}
          ask={ask}
          onCommitted={() => setPicks(NO_PICKS)}
          ja={ja}
        />
      )}
    </section>
  );
}

function Strip({ tone = "info", children }: { tone?: "info" | "warning"; children: ReactNode }) {
  return <p className="git-strip" data-tone={tone} role="status">{tone === "warning" ? <AlertTriangle size={13} /> : <Info size={13} />}<span>{children}</span></p>;
}

function Branch({ repository, ja }: { repository: GitRepository; ja: boolean }) {
  const { upstream, ahead, behind } = repository;
  const name = branchName(repository, ja);
  return (
    <span className="git-head__branch" title={upstream === null ? name : `${name} → ${upstream}`}>
      <GitBranch size={13} />
      <b>{name}</b>
      {ahead ? <span title={ja ? `未プッシュのコミット ${ahead} 件` : `${ahead} 个提交还没有推送`}><ArrowUp size={11} />{ahead}</span> : null}
      {behind ? <span title={ja ? `リモートに新しいコミット ${behind} 件` : `远端有 ${behind} 个新提交`}><ArrowDown size={11} />{behind}</span> : null}
    </span>
  );
}

/** 没有未提交的改动：满月与最近的提交 */
function CleanTree({ repository, commits, ja }: { repository: GitRepository; commits: readonly GitCommit[]; ja: boolean }) {
  const date = new Intl.DateTimeFormat(ja ? "ja-JP" : "zh-CN", { month: "numeric", day: "numeric", hour: "2-digit", minute: "2-digit" });
  return (
    <div className="git-clean">
      <div className="review-empty-state">
        <MoonPhase fraction={1} size={40} />
        <h3 className="review-empty-title">{ja ? "未コミットの変更はありません" : "没有未提交的改动"}</h3>
        {repository.ahead ? <p className="review-empty-desc">{ja ? `未プッシュのコミットが ${repository.ahead} 件あります` : `有 ${repository.ahead} 个提交还没有推送`}</p> : null}
        {repository.head === null ? <p className="review-empty-desc">{ja ? "このリポジトリにはまだコミットがありません" : "这个仓库还没有提交"}</p> : null}
      </div>
      {commits.length > 0 ? (
        <ol className="git-log" aria-label={ja ? "最近のコミット" : "最近的提交"}>
          {commits.map((commit) => (
            <li key={commit.hash} title={`${commit.hash}\n${commit.author}`}>
              <code>{commit.shortHash}</code>
              <span>{commit.subject}</span>
              <time dateTime={new Date(commit.time * 1000).toISOString()}>{date.format(commit.time * 1000)}</time>
            </li>
          ))}
        </ol>
      ) : null}
    </div>
  );
}
