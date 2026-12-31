import { AlertTriangle, Check, GitCommitHorizontal, Loader2, PenLine, Square, X } from "lucide-react";
import { useRef } from "react";
import { describeRunFailure, runFailure } from "../../domain/run-failure";
import { ChatClientError, type StreamChatOptions } from "../../services/chat-client";
import { cancelGitCommit, commitGit, readCommitMaterial, type GitSelection } from "../../services/git-client";
import { emitWorkspaceFilesChanged } from "../../services/workspace-events";
import { cleanCommitMessage, commitPrompt, SUBJECT_LIMIT, subjectLength } from "./commit-message";
import type { CommitNotice, CommitSession } from "./commit-session";

/** 当前对话之外的一次性请求。调用时定下当前模型，返回发送函数 */
export type AskModel = () => (text: string, options: Pick<StreamChatOptions, "onDelta" | "signal">) => Promise<void>;

/** 交给 Agent 的钩子输出只取末尾，错误通常在最后 */
const HOOK_OUTPUT_CHARS = 4_000;

/** 与对话里的失败提示同一套说明，附上脱敏后的原始原因 */
function describeFailure(error: unknown, ja: boolean): string {
  if (!(error instanceof ChatClientError)) return error instanceof Error ? error.message : String(error);
  const failure = runFailure(error.code, error.detail, Date.now());
  const { title } = describeRunFailure(failure, ja ? "ja-JP" : "zh-CN");
  return failure.detail === undefined ? title : `${title}${failure.detail}`;
}

export interface CommitFormProps {
  workspace: string;
  session: CommitSession;
  update: (patch: Partial<CommitSession>) => void;
  selection: GitSelection;
  fileCount: number;
  /** 可能存有密钥的文件，生成说明时不发送其内容 */
  hidden: string[];
  /** 仓库当前不能提交的原因 */
  blocked?: string;
  ask?: AskModel;
  onCommitted: () => void;
  ja: boolean;
}

export function CommitForm({ workspace, session, update, selection, fileCount, hidden, blocked, ask, onCommitted, ja }: CommitFormProps) {
  const t = (zh: string, jp: string) => (ja ? jp : zh);
  const input = useRef<HTMLTextAreaElement>(null);
  const { message, task } = session;
  const length = subjectLength(message);
  const ready = task === undefined && blocked === undefined && fileCount > 0;
  const canCommit = ready && message.trim() !== "";

  const commit = async () => {
    if (!canCommit) return;
    const id = crypto.randomUUID();
    update({ task: { kind: "commit", stop: () => void cancelGitCommit(id) }, notice: undefined });
    const result = await commitGit(workspace, selection, message, id);
    if ("error" in result) {
      update({ task: undefined, notice: { kind: "error", text: result.error } });
      return;
    }
    if (result.status === "rejected") {
      update({ task: undefined, notice: { kind: "rejected", reason: result.reason, output: result.output } });
      // 没有通过的钩子也可能已经改动了文件
      emitWorkspaceFilesChanged({ workspace });
      return;
    }
    const { commit: created, warning } = result;
    update({ message: "", task: undefined, notice: { kind: "committed", hash: created.shortHash, subject: created.subject, ...(warning !== undefined ? { warning } : {}) } });
    onCommitted();
    emitWorkspaceFilesChanged({ workspace });
  };

  const draft = async () => {
    if (ask === undefined || !ready) return;
    const controller = new AbortController();
    const send = ask();
    const previous = message;
    update({ task: { kind: "draft", stop: () => controller.abort() }, notice: undefined });
    let text = "";
    let frame = 0;
    try {
      const material = await readCommitMaterial(workspace, selection, hidden);
      if ("error" in material) throw new Error(material.error);
      controller.signal.throwIfAborted();
      await send(commitPrompt(material, previous.trim(), ja), {
        signal: controller.signal,
        onDelta(delta) {
          text += delta;
          // 每帧最多更新一次输入框
          if (frame === 0) frame = requestAnimationFrame(() => { frame = 0; update({ message: cleanCommitMessage(text) }); });
        },
      });
      controller.signal.throwIfAborted();
      const result = cleanCommitMessage(text);
      if (result === "") throw new Error(t("模型没有返回内容", "モデルから内容が返されませんでした"));
      update({
        message: result,
        task: undefined,
        notice: material.truncated || previous.trim() !== "" ? { kind: "drafted", truncated: material.truncated, previous } : undefined,
      });
      input.current?.focus();
    } catch (error) {
      update({
        message: previous,
        task: undefined,
        notice: controller.signal.aborted ? undefined : { kind: "error", text: t(`没能生成提交说明：${describeFailure(error, ja)}`, `コミットメッセージを生成できませんでした：${describeFailure(error, ja)}`) },
      });
    } finally {
      cancelAnimationFrame(frame);
    }
  };

  const draftTitle = ask === undefined
    ? t("先在设置里配置模型，才能生成说明", "先に設定でモデルを追加してください")
    : t("把所选文件的差异发给当前模型，由它撰写说明", "選択したファイルの差分を現在のモデルに送り、メッセージを作成します");
  return (
    <form className="commit-form" onSubmit={(event) => { event.preventDefault(); void commit(); }}>
      <textarea
        ref={input}
        aria-label={t("提交说明", "コミットメッセージ")}
        placeholder={t("提交说明（Ctrl+Enter 提交）", "コミットメッセージ（Ctrl+Enter でコミット）")}
        value={message}
        rows={Math.min(8, Math.max(2, message.split("\n").length))}
        readOnly={task !== undefined}
        spellCheck={false}
        onChange={(event) => update({ message: event.target.value })}
        onKeyDown={(event) => {
          if (event.key !== "Enter" || !(event.ctrlKey || event.metaKey) || event.nativeEvent.isComposing) return;
          event.preventDefault();
          void commit();
        }}
      />
      <div className="commit-form__bar">
        {task === undefined ? (
          <button type="button" className="review-ghost-btn" disabled={ask === undefined || !ready} title={draftTitle} onClick={() => void draft()}>
            <PenLine size={12} /> {t("生成说明", "メッセージを生成")}
          </button>
        ) : (
          <button type="button" className="review-ghost-btn" onClick={task.stop}>
            <Square size={10} fill="currentColor" /> {task.kind === "draft" ? t("停止生成", "生成を停止") : t("中止提交", "コミットを中止")}
          </button>
        )}
        <span className="commit-form__hint">
          {blocked ?? (length > SUBJECT_LIMIT ? t(`首行 ${length} 字，建议不超过 ${SUBJECT_LIMIT}`, `1 行目 ${length} 文字（${SUBJECT_LIMIT} 文字以内を推奨）`) : null)}
        </span>
        <button type="submit" className="review-primary-btn" disabled={!canCommit && task?.kind !== "commit"} aria-disabled={task?.kind === "commit"}>
          {task?.kind === "commit" ? <Loader2 size={12} className="review-spin" /> : <GitCommitHorizontal size={13} />}
          {task?.kind === "commit"
            ? t("正在提交…", "コミット中…")
            : fileCount === 0 ? t("提交", "コミット") : t(`提交 ${fileCount} 个文件`, `${fileCount} ファイルをコミット`)}
        </button>
      </div>
    </form>
  );
}

export interface CommitNoticeViewProps {
  notice: CommitNotice;
  onDismiss: () => void;
  onRestoreDraft: (text: string) => void;
  onAskAgent?: (text: string) => void;
  ja: boolean;
}

export function CommitNoticeView({ notice, onDismiss, onRestoreDraft, onAskAgent, ja }: CommitNoticeViewProps) {
  const t = (zh: string, jp: string) => (ja ? jp : zh);
  const dismiss = (
    <button type="button" className="commit-notice__close" aria-label={t("关闭提示", "通知を閉じる")} onClick={onDismiss}><X size={13} /></button>
  );
  if (notice.kind === "committed") {
    return (
      <div className="commit-notice commit-notice--done" role="status">
        <Check size={14} />
        <div>
          <p>{t("已提交", "コミットしました")} <code>{notice.hash}</code> {notice.subject}</p>
          {notice.warning === undefined ? null : <p role="alert">{notice.warning}</p>}
        </div>
        {dismiss}
      </div>
    );
  }
  if (notice.kind === "drafted") {
    return (
      <div className="commit-notice" role="status">
        <PenLine size={13} />
        <div>
          <p>
            {notice.truncated ? t("差异较长，说明只参考了其中一部分，请核对。", "差分が長いため、一部だけを参考に作成しました。内容をご確認ください。") : t("已根据差异重写说明。", "差分をもとに書き直しました。")}
          </p>
          {notice.previous.trim() === "" ? null : <button type="button" onClick={() => onRestoreDraft(notice.previous)}>{t("恢复我写的内容", "元の内容に戻す")}</button>}
        </div>
        {dismiss}
      </div>
    );
  }

  const title = notice.kind === "error" ? notice.text : {
    identity: t("还没有设置 Git 用户名和邮箱。在终端运行下面两行（换成自己的信息），再回来提交：", "Git のユーザー名とメールアドレスが未設定です。ターミナルで次の 2 行を自分の情報に置き換えて実行してから、もう一度コミットしてください："),
    empty: t("所选文件与上次提交相同，没有可以提交的内容。", "選択したファイルは前回のコミットと同じで、コミットする内容がありません。"),
    hook: t("提交钩子没有通过，没有生成提交。", "コミットフックが失敗したため、コミットは作成されていません。"),
    cancelled: t("已中止，没有生成提交。", "中止しました。コミットは作成されていません。"),
    timed_out: t("提交钩子运行太久，已中止，没有生成提交。", "コミットフックの実行が長すぎたため中止しました。コミットは作成されていません。"),
    git: t("Git 没有完成提交。", "Git がコミットを完了できませんでした。"),
  }[notice.reason];
  const output = notice.kind === "error" ? ""
    : notice.reason === "identity" ? 'git config --global user.name "你的名字"\ngit config --global user.email "you@example.com"' : notice.output.trim();
  const fixable = notice.kind === "rejected" && notice.reason === "hook" && output !== "";
  return (
    <div className="commit-notice commit-notice--error" role="alert">
      <AlertTriangle size={14} />
      <div>
        <p>{title}</p>
        {output === "" ? null : <pre>{output}</pre>}
        {fixable && onAskAgent !== undefined ? (
          <button
            type="button"
            onClick={() => onAskAgent(`${t("提交时钩子没有通过，请根据下面的输出修复问题，不要绕过钩子：", "コミットフックが失敗しました。次の出力をもとに問題を修正してください。フックは回避しないでください：")}\n\n\`\`\`text\n${output.slice(-HOOK_OUTPUT_CHARS)}\n\`\`\``)}
          >
            {t("交给 Agent 修复", "Agent に修正を依頼")}
          </button>
        ) : null}
      </div>
      {dismiss}
    </div>
  );
}
