import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { AlertTriangle, Check, ChevronDown, Circle, GitCommitHorizontal, GitCompareArrows, Loader2, RotateCcw, Undo2 } from "lucide-react";
import { useLocale } from "../../i18n/locale-context";
import {
  keepRunChange,
  listRunChanges,
  readRunChange,
  restoreRunChange,
  revertRunChange,
  revertRunChanges,
  type RunChangeContent,
  type RunChangeResult,
  type RunChangesResult,
  type RunFileChange,
} from "../../services/desktop-bridge";
import { emitWorkspaceFilesChanged, subscribeWorkspaceFilesChanged } from "../../services/workspace-events";
import { MoonPhase } from "../brand/MoonPhase";
import { runChangeStateLabel } from "../chat/run-change-state";
import { revertSelectedHunks, toReviewHunks, type ReviewHunk } from "./diff-merge";
import { HunkControls, HunkList } from "./HunkList";
import { LineCounts } from "./LineCounts";
import { PathLabel } from "./PathLabel";
import { totalLineCount, useRunLineCounts } from "./run-line-counts";
import { useHunkView } from "./use-hunk-view";
import "./task-review.css";

export interface TaskReviewPanelProps {
  /** 运行所在的工作区；读写都显式落到这里，与界面当前项目无关 */
  workspace: string;
  runId: string;
  /** 任务仍在进行，改动会陆续出现 */
  running?: boolean;
  refreshKey?: number;
  /** 打开审阅时定位到这个文件；focusKey 变化即重新定位，重复点击同一个文件也有效 */
  focusPath?: string;
  focusKey?: number;
  /** 转去提交这些文件；任务不属于当前项目时缺省 */
  onCommit?: (paths: string[]) => void;
}

const KIND_BADGE = { added: "A", deleted: "D", modified: "M" } as const;
const STATE_ICON = { agent: Circle, reviewed: Check, reverted: Undo2, conflict: AlertTriangle } as const;
const NO_HUNKS: ReadonlyArray<ReviewHunk> = [];
const NO_PICKS: readonly boolean[] = [];

/**
 * 本次任务的改动审阅：基线是任务第一次改动该文件之前的内容，不是 Git HEAD。
 * Agent 已经写入工作区，这里提供“保留 / 撤销”：未处理的块保持现状；
 * 任务写入后又被修改过的文件以冲突呈现，不允许直接撤销。
 */
export function TaskReviewPanel({ workspace, runId, running = false, refreshKey = 0, focusPath, focusKey, onCommit }: TaskReviewPanelProps) {
  const ja = useLocale() === "ja-JP";
  const t = (zh: string, jp: string) => (ja ? jp : zh);
  const [changes, setChanges] = useState<RunFileChange[] | null>(null);
  const [listError, setListError] = useState<string | undefined>(undefined);
  const [selectedPath, setSelectedPath] = useState<string | null>(focusPath ?? null);
  const [filesOpen, setFilesOpen] = useState(true);
  const [loadedContent, setContent] = useState<RunChangeContent | null>(null);
  // 只显示与当前选中文件对应的内容，切换文件时不会短暂显示上一个文件
  const content = loadedContent !== null && loadedContent.change.path === selectedPath ? loadedContent : null;
  // 勾选只对当前版本的内容有效：文件再变化后自动作废，重新读到同一版本时保留
  const version = content === null ? undefined : `${content.change.path}\u0000${content.current.digest}`;
  const [picks, setPicks] = useState<{ version: string | undefined; hunks: readonly boolean[] }>({ version: undefined, hunks: [] });
  const selection = picks.version === version ? picks.hunks : NO_PICKS;
  const [busy, setBusy] = useState(false);
  /** undo 是撤销后得到的版本，据此反悔；之后文件又改过就不再覆盖 */
  const [notice, setNotice] = useState<{ tone: "info" | "error"; text: string; path?: string; undo?: RunFileChange } | null>(null);
  const [reloadKey, setReloadKey] = useState(0);

  // 新的定位请求在渲染期处理，不经过 effect
  const [handledFocus, setHandledFocus] = useState({ path: focusPath, key: focusKey });
  if (handledFocus.path !== focusPath || handledFocus.key !== focusKey) {
    setHandledFocus({ path: focusPath, key: focusKey });
    if (focusPath !== undefined && (changes === null || changes.some((change) => change.path === focusPath))) {
      setSelectedPath(focusPath);
      setFilesOpen(true);
      setNotice(null);
    }
  }

  // 撤销、保存或恢复检查点后重新读取，避免基于过期内容操作
  useEffect(() => subscribeWorkspaceFilesChanged((event) => {
    if (event.workspace === workspace) setReloadKey((key) => key + 1);
  }), [workspace]);

  useEffect(() => {
    let cancelled = false;
    void listRunChanges(workspace, runId).then((result) => {
      if (cancelled) return;
      if ("error" in result) {
        setListError(result.error);
        setChanges([]);
        return;
      }
      setListError(undefined);
      setChanges(result);
      setSelectedPath((previous) => (previous !== null && result.some((change) => change.path === previous) ? previous : result[0]?.path ?? null));
    });
    return () => {
      cancelled = true;
    };
  }, [workspace, runId, refreshKey, reloadKey]);

  useEffect(() => {
    if (selectedPath === null) return;
    let cancelled = false;
    void readRunChange(workspace, runId, selectedPath).then((result) => {
      if (cancelled) return;
      if ("error" in result) {
        setContent(null);
        setNotice({ tone: "error", text: result.error });
        return;
      }
      setContent(result);
    });
    return () => {
      cancelled = true;
    };
  }, [workspace, runId, selectedPath, reloadKey, refreshKey]);

  const selectedRow = useRef<HTMLButtonElement>(null);
  useEffect(() => {
    selectedRow.current?.scrollIntoView?.({ block: "nearest" });
  }, [selectedPath, filesOpen, changes]);

  const lossless = content !== null && content.baseline.lossless && content.current.lossless;
  /** 整份新增或删除时没有可以单独撤销的块 */
  const whole = content !== null && !(content.baseline.present && content.current.present);
  const textual = lossless && !whole;
  const hunks = useMemo(
    () => (content !== null && lossless ? toReviewHunks(content.baseline.content, content.current.content) : NO_HUNKS),
    [content, lossless],
  );
  const [view, listRef] = useHunkView(hunks ?? NO_HUNKS, selectedPath);
  const counts = useRunLineCounts(workspace, runId, changes ?? undefined);

  // 内容还在读取时先用列表里的条目，工具栏与焦点因此保持不动
  const selected = content?.change ?? changes?.find((change) => change.path === selectedPath);
  const actionable = selected?.state === "agent" || selected?.state === "reviewed";
  const pending = (changes ?? []).filter((change) => change.state === "agent");
  const conflicts = (changes ?? []).filter((change) => change.state === "conflict").length;
  const total = changes?.length ?? 0;
  const handled = total - pending.length - conflicts;
  const remaining = (changes ?? []).filter((change) => change.state !== "reverted").map((change) => change.path);

  const finish = useCallback(
    (result: RunChangeResult | RunChangesResult, success: string, paths: string[], undoable: boolean) => {
      if (result.ok) {
        const path = paths.length === 1 ? paths[0] : undefined;
        setNotice({ tone: "info", text: success, path, undo: undoable && "change" in result ? result.change : undefined });
        emitWorkspaceFilesChanged({ workspace, paths });
      } else {
        setNotice({
          tone: "error",
          text: result.conflict ? t(`未覆盖：${result.error}`, `上書きしていません：${result.error}`) : result.error,
        });
        setReloadKey((key) => key + 1);
        // 批量撤销可能已处理了一部分文件，刷新所有视图
        if (paths.length > 1) emitWorkspaceFilesChanged({ workspace, paths });
      }
      return result.ok;
    },
    // eslint-disable-next-line react-hooks/exhaustive-deps
    [workspace, ja],
  );

  /** 整个文件处理完后转到下一个待处理的文件；没有时留在原处 */
  const advance = (path: string) => {
    if (changes === null) return;
    const index = changes.findIndex((change) => change.path === path);
    const next = [...changes.slice(index + 1), ...changes.slice(0, Math.max(0, index))].find((change) => change.state === "agent");
    if (next !== undefined) setSelectedPath(next.path);
  };

  const revertSelected = async () => {
    if (content === null || !textual) return;
    const merged = revertSelectedHunks(content.baseline.content, content.current.content, selection);
    if (merged === undefined) {
      setNotice({ tone: "error", text: t("文件内容已变化，无法按块撤销，请刷新后重试。", "ファイル内容が変わったため、ブロック単位で取り消せません。更新してから再試行してください。") });
      return;
    }
    setBusy(true);
    try {
      finish(await revertRunChange(workspace, runId, content.change.path, content.current.digest, merged), t("已撤销所选改动，其余改动保持不变。", "選択した変更を取り消しました。その他の変更はそのままです。"), [content.change.path], true);
    } finally {
      setBusy(false);
    }
  };

  const revertFile = async () => {
    if (content === null) return;
    const { path } = content.change;
    setBusy(true);
    try {
      if (finish(await revertRunChange(workspace, runId, path, content.current.digest), t("已撤销该文件的本次改动。", "このファイルへの今回の変更を取り消しました。"), [path], true)) advance(path);
    } finally {
      setBusy(false);
    }
  };

  const keepFile = async () => {
    if (content === null || busy) return;
    const { path } = content.change;
    setBusy(true);
    try {
      if (finish(await keepRunChange(workspace, runId, path, content.current.digest), t("已保留该文件的改动。", "このファイルの変更を残しました。"), [path], false)) advance(path);
    } finally {
      setBusy(false);
    }
  };

  /** 撤销全部待处理文件；已处理（保留或部分撤销）与冲突的文件不在其中 */
  const revertAllPending = async () => {
    if (pending.length === 0) return;
    setBusy(true);
    try {
      const items = pending.map((change) => ({ path: change.path, expectedDigest: change.current.digest }));
      finish(
        await revertRunChanges(workspace, runId, items),
        t(`已撤销 ${pending.length} 个待处理文件的改动。`, `未処理の ${pending.length} ファイルの変更を取り消しました。`),
        pending.map((change) => change.path),
        false,
      );
    } finally {
      setBusy(false);
    }
  };

  const restoreAgentVersion = async ({ path, current }: RunFileChange) => {
    setBusy(true);
    try {
      finish(await restoreRunChange(workspace, runId, path, current.digest), t("已恢复为 Agent 写入的版本。", "Agent が書き込んだ版に戻しました。"), [path], false);
    } finally {
      setBusy(false);
    }
  };

  if (changes !== null && changes.length === 0) {
    return (
      <section className="review-panel review-panel--empty" aria-label={t("本次任务改动", "今回のタスクの変更")}>
        <div className="review-empty-state">
          <GitCompareArrows size={36} className="review-empty-icon" />
          <h3 className="review-empty-title">
            {listError ?? (running
              ? t("还没有改动文件", "まだファイルは変更されていません")
              : t("本次任务没有改动文件", "今回のタスクはファイルを変更していません"))}
          </h3>
          <p className="review-empty-desc">
            {running && listError === undefined
              ? t("任务正在进行，Agent 写入的文件会立即出现在这里。", "タスクは進行中です。Agent が書き込んだファイルはすぐここに表示されます。")
              : t("这里只显示该任务自己改动的文件，基线是任务改动前的内容。", "ここにはこのタスク自身が変更したファイルだけを表示します。基準はタスクが変更する前の内容です。")}
          </p>
        </div>
      </section>
    );
  }

  const waiting = busy || content === null;
  const pickedCount = selection.filter(Boolean).length;
  return (
    <section className="review-panel task-review" aria-label={t("本次任务改动", "今回のタスクの変更")}>
      <div className="task-review__summary">
        <MoonPhase fraction={total === 0 ? 0 : handled / total} size={16} />
        {total > 0 && handled === total ? (
          <span className="task-review__done" role="status">{t("全部文件已处理", "すべてのファイルを処理しました")}</span>
        ) : (
          <span>
            {t(`已处理 ${handled}/${total}`, `処理済み ${handled}/${total}`)}
            {conflicts > 0 ? <span className="task-review__conflicts">{t(` · ${conflicts} 个冲突`, ` · 競合 ${conflicts} 件`)}</span> : null}
          </span>
        )}
        <LineCounts count={changes === null ? undefined : totalLineCount(changes, counts)} ja={ja} />
        <span className="task-review__overall">
          {pending.length > 0 ? (
            <button type="button" className="review-ghost-btn review-ghost-btn--danger" disabled={busy} onClick={() => void revertAllPending()}>
              <RotateCcw size={12} /> {t(`撤销全部待处理（${pending.length}）`, `未処理をすべて取り消す（${pending.length}）`)}
            </button>
          ) : null}
          {onCommit !== undefined && remaining.length > 0 ? (
            <button type="button" className="review-ghost-btn" disabled={busy} title={t("转到工作区 Git，只勾选这次任务改动的文件", "ワークスペース Git に移動し、このタスクが変更したファイルだけを選択します")} onClick={() => onCommit(remaining)}>
              <GitCommitHorizontal size={13} /> {t("去提交", "コミットへ")}
            </button>
          ) : null}
        </span>
      </div>
      <div className="task-review__body" data-files={filesOpen ? "open" : "closed"}>
        <div className="task-review__files">
          <button type="button" className="task-review__toggle" aria-expanded={filesOpen} onClick={() => setFilesOpen((open) => !open)}>
            <ChevronDown size={13} />
            {t("改动文件", "変更ファイル")}
            {changes === null ? <Loader2 size={12} className="review-spin" /> : <span>{total}</span>}
          </button>
          {filesOpen && changes !== null ? (
            <div className="task-review__list">
              {changes.map((change) => {
                const current = change.path === selectedPath;
                const split = change.path.lastIndexOf("/") + 1;
                const label = runChangeStateLabel(change, ja);
                const count = counts.get(change.path);
                const StateIcon = STATE_ICON[change.state];
                return (
                  <button
                    key={change.path}
                    ref={current ? selectedRow : undefined}
                    type="button"
                    className="task-review__file"
                    data-state={change.state}
                    aria-current={current ? "true" : undefined}
                    aria-label={t(`${change.path}，${label}`, `${change.path}、${label}`)}
                    title={change.path}
                    onClick={() => { setSelectedPath(change.path); setNotice(null); }}
                  >
                    <span className="review-file__badge">{KIND_BADGE[change.kind]}</span>
                    <span className="task-review__name">{change.path.slice(split)}</span>
                    <span className="task-review__directory"><span>{change.path.slice(0, Math.max(0, split - 1))}</span></span>
                    <span className="task-review__count">
                      {count === null ? t("无法统计", "集計不可") : <LineCounts count={count} ja={ja} />}
                    </span>
                    <span className="task-review__state"><StateIcon size={12} aria-hidden="true" />{label}</span>
                  </button>
                );
              })}
            </div>
          ) : null}
        </div>

        <div className="review-content">
          {selected === undefined ? null : (
            <>
              <header className="task-review__head">
                <p className="task-review__path" title={selected.path}>
                  <PathLabel path={selected.path} />
                  {filesOpen ? null : <LineCounts count={counts.get(selected.path) ?? undefined} ja={ja} />}
                  {selected.source === "command" ? <span className="task-review__source">{t("由命令产生", "コマンドによる変更")}</span> : null}
                </p>
                <div className="task-review__tools">
                  <HunkControls view={view} ja={ja} />
                  {actionable ? (
                    <span className="task-review__actions">
                      {whole ? null : (
                        <button type="button" className="review-ghost-btn review-ghost-btn--danger" disabled={waiting || pickedCount === 0} onClick={() => void revertSelected()}>
                          {t("撤销所选块", "選択分を取り消す")}{pickedCount > 0 ? ` (${pickedCount})` : ""}
                        </button>
                      )}
                      <button type="button" className="review-ghost-btn review-ghost-btn--danger" disabled={waiting} onClick={() => void revertFile()}>
                        <RotateCcw size={12} /> {selected.kind === "added" ? t("撤销（删除新文件）", "取り消す（新規ファイルを削除）") : t("撤销整个文件", "ファイル全体を取り消す")}
                      </button>
                      {selected.state === "agent" ? (
                        // 用 aria-disabled 而不是 disabled：转到下一个文件时焦点留在按钮上，可以连续按回车
                        <button type="button" className="review-primary-btn" aria-disabled={waiting} onClick={() => void keepFile()}>
                          <Check size={12} /> {t("保留", "残す")}
                        </button>
                      ) : null}
                    </span>
                  ) : selected.state === "reverted" ? (
                    <span className="task-review__actions">
                      <button type="button" className="review-ghost-btn" disabled={busy} onClick={() => void restoreAgentVersion(selected)}>
                        <Undo2 size={12} /> {t("恢复 Agent 版本", "Agent の版に戻す")}
                      </button>
                    </span>
                  ) : null}
                </div>
              </header>
              {selected.state === "conflict" ? (
                <p className="task-review__conflict" role="alert">
                  <AlertTriangle size={13} />
                  {t("该文件在本次任务写入之后又被修改（可能是你或其他任务），差异中包含不属于本任务的内容，因此不能直接撤销。",
                    "このファイルはタスクの書き込み後に変更されました（あなたまたは別のタスク）。差分にこのタスク以外の内容が含まれるため、そのまま取り消せません。")}
                </p>
              ) : null}
              {content === null ? (
                <div className="review-content__loading task-review__loading"><Loader2 size={16} className="review-spin" /></div>
              ) : !lossless ? (
                <p className="review-content__placeholder">{t("不是 UTF-8 文本，无法显示差异，只能整个文件处理。", "UTF-8 テキストではないため差分を表示できません。ファイル全体の処理のみ可能です。")}</p>
              ) : hunks === undefined ? (
                <p className="review-content__placeholder">{t("改动太大，没有逐块显示。仍可以整个文件保留或撤销。", "変更が大きすぎるため、ブロックごとの表示を省略しました。ファイル全体で残すか取り消せます。")}</p>
              ) : hunks.length === 0 ? (
                <p className="review-content__placeholder">{t("与改动前没有差异", "変更前との差分はありません")}</p>
              ) : (
                <HunkList
                  key={content.change.path}
                  view={view}
                  listRef={listRef}
                  path={content.change.path}
                  before={content.baseline.content}
                  after={content.current.content}
                  ja={ja}
                  whole={whole}
                  isPicked={(index) => selection[index] === true}
                  renderPick={actionable ? (index) => (
                    <label className="task-review__pick">
                      <input
                        type="checkbox"
                        checked={selection[index] === true}
                        onChange={(event) => setPicks({ version, hunks: hunks.map((_, other) => (other === index ? event.target.checked : selection[other] === true)) })}
                      />
                      {t("撤销此块", "このブロックを取り消す")}
                    </label>
                  ) : undefined}
                />
              )}
            </>
          )}
        </div>
      </div>
      {/* 放在底部：出现时不会把工具栏挤下去，连续点“保留”不会点空 */}
      {notice !== null ? (
        <div className={`task-review__notice task-review__notice--${notice.tone}`} role={notice.tone === "error" ? "alert" : "status"}>
          <span>
            {notice.path !== undefined ? <code title={notice.path}>{notice.path.slice(notice.path.lastIndexOf("/") + 1)}</code> : null}
            {notice.text}
          </span>
          {notice.undo !== undefined ? (
            <button type="button" disabled={busy} onClick={() => void restoreAgentVersion(notice.undo!)}>
              <Undo2 size={12} /> {t("恢复 Agent 版本", "Agent の版に戻す")}
            </button>
          ) : null}
        </div>
      ) : null}
    </section>
  );
}
