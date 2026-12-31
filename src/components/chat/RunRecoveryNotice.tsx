import { useContext, useState } from "react";
import type { ChatMessage, Locale, RunRecoveryRecord } from "../../domain/chat";
import { finishedSideEffects, unconfirmedOperations, type UnconfirmedOperation } from "../../domain/run-result";
import { ConfirmDialog } from "../ConfirmDialog";
import { FollowUpContext, OpenReviewContext } from "./review-context";

function statusText(recovery: RunRecoveryRecord, ja: boolean): string {
  const base = (() => {
    switch (recovery.status) {
      case "completed":
        return ja ? "タスクはバックグラウンドで完了しましたが、最後の出力を受け取れませんでした。" : "任务已在后台完成，但最后的输出没有接收到。";
      case "failed":
        return ja ? "タスクはバックグラウンドで失敗しました。最後の出力は受け取れていません。" : "任务已在后台失败，最后的输出没有接收到。";
      case "cancelled":
        return ja ? "タスクはバックグラウンドでキャンセルされました。" : "任务已在后台取消。";
      case "interrupted":
        return ja ? "タスクは終了前に中断されました（アプリの終了またはゲートウェイの再起動）。" : "任务在结束前被中断（应用退出或网关重启）。";
      case "unknown":
        return ja ? "タスクの結果を確認できません（ゲートウェイに記録がないか、接続できません）。" : "无法确认任务结果（网关没有这次运行的记录或无法连接）。";
    }
  })();
  return recovery.gap === true ? `${base}${ja ? "一部の過程は復元できませんでした。" : "部分过程未能回填。"}` : base;
}

function describe(operation: UnconfirmedOperation): string {
  return operation.target !== undefined ? `${operation.name} ${operation.target}` : operation.name;
}

const MAX_REPEATED = 3;

function repeatText(finished: readonly string[], ja: boolean): string {
  const list = finished.slice(0, MAX_REPEATED).join("、");
  const more = finished.length > MAX_REPEATED;
  return ja
    ? `完了済みの書き込みやコマンドがもう一度実行されます：${list}${more ? ` など ${finished.length} 件` : ""}。変更されたファイルは自動で元に戻りません。続きから進めるには「タスクを続ける」を使ってください。`
    : `已经完成的写入和命令会再执行一遍：${list}${more ? ` 等 ${finished.length} 项` : ""}。已改动的文件不会自动撤销；想接着往下做，请用“继续任务”。`;
}

function continuationPrompt(message: ChatMessage, operations: ReadonlyArray<UnconfirmedOperation>, ja: boolean): string {
  const { recovery, loopStopped } = message;
  const loop = recovery === undefined && loopStopped === true;
  const list = operations.map((operation) => `- ${describe(operation)}`).join("\n");
  if (ja) {
    return [
      loop ? "前回は同じ操作を繰り返したため停止しました。別の方法を試してください。" :
        recovery ? `前回のタスクは正常に終了しませんでした（${statusText(recovery, true)}）。` : "前回のタスクは正常に終了しませんでした。",
      operations.length > 0 ? `次の操作は結果が確認できていません：\n${list}` : "",
      operations.length === 0 ? "まず現在のファイルと状態を確認し、完了した作業を繰り返さずに残りのタスクを続けてください。"
        : "まず現在のファイルと状態を確認し、これらの操作が反映されているかを確かめてからタスクを続けてください。実行済み・未実行のどちらとも決めつけないでください。",
    ].filter(Boolean).join("\n");
  }
  return [
    loop ? "上次任务因重复操作而停止，请换一种方法继续。" :
      recovery ? `上次任务没有正常结束（${statusText(recovery, false)}）` : "上次任务没有正常结束。",
    operations.length > 0 ? `以下操作没有确认结果：\n${list}` : "",
    operations.length === 0 ? "请先检查当前文件和状态，保留已有进展，继续完成剩余任务，避免重复执行。"
      : "请先检查当前文件和状态，确认这些操作是否已生效，再继续完成任务；不要假设它们已执行或未执行。",
  ].filter(Boolean).join("\n");
}

interface RecoveryProps {
  message: ChatMessage;
  locale: Locale;
  latest: boolean;
  onRegenerate?: () => void;
}

/**
 * 运行没能正常接收到终止事件时的说明与入口：查看该运行的改动、继续任务（附上未确认结果的操作）、
 * 重新尝试（写入或命令没有确认结果、或已经成功时先确认，因为重新执行会重复）。任何操作都不会自动重放。
 */
export function RunRecoveryNotice({ message, locale, latest, onRegenerate }: RecoveryProps) {
  const ja = locale === "ja-JP";
  if (message.reconnecting === true) {
    return (
      <div className="message-bubble__run-note message-bubble__run-note--warning" role="status">
        <span>{ja ? "ゲートウェイとの接続が切れました。再接続しています…" : "与本地网关的连接中断，正在重新连接…"}</span>
      </div>
    );
  }
  const recovery = message.recovery;
  if (recovery === undefined) return null;
  return (
    <div className="message-bubble__run-note message-bubble__run-note--warning run-recovery" role="status">
      <span>{statusText(recovery, ja)}</span>
      <RunRecoveryActions message={message} locale={locale} latest={latest} onRegenerate={onRegenerate} />
    </div>
  );
}

/** 继续时只发送状态核对指令和未确认的操作，避免把上游错误原文带回模型。 */
export function RunRecoveryActions({ message, locale, latest, onRegenerate }: RecoveryProps) {
  const openReview = useContext(OpenReviewContext);
  const followUp = useContext(FollowUpContext);
  const [confirming, setConfirming] = useState(false);
  const ja = locale === "ja-JP";
  const operations = unconfirmedOperations(message);
  const sideEffects = operations.filter((operation) => operation.sideEffect);
  const finished = finishedSideEffects(message);
  const workspace = message.run?.workspace ?? null;
  const recovery = message.recovery;
  const loop = recovery === undefined && message.loopStopped === true;
  const canResume = latest && !(recovery?.status === "completed" && recovery.gap === true);
  return (
    <>
      {operations.length > 0 ? (
        <span className="run-recovery__operations">
          {ja ? "結果未確認の操作：" : "未确认结果的操作："}{operations.map(describe).join("、")}
          {ja ? "（自動で再実行はしません）" : "（不会自动重放）"}
        </span>
      ) : null}
      <span className="run-recovery__actions">
        {canResume && followUp !== undefined ? (
          <button type="button" onClick={() => followUp(continuationPrompt(message, operations, ja))}>
            {loop ? (ja ? "別の方法で続ける" : "换个思路继续") : (ja ? "タスクを続ける" : "继续任务")}
          </button>
        ) : null}
        {latest && message.run !== undefined && workspace !== null && openReview !== undefined ? (
          <button type="button" onClick={() => openReview({ runId: message.run!.id, workspace })}>{ja ? "変更を確認" : "查看改动"}</button>
        ) : null}
        {canResume && !loop && onRegenerate !== undefined ? (
          <button type="button" onClick={() => (sideEffects.length > 0 || finished.length > 0 ? setConfirming(true) : onRegenerate())}>{ja ? "やり直す" : "重新尝试"}</button>
        ) : null}
      </span>
      <ConfirmDialog
        open={canResume && confirming}
        title={ja ? "最初からやり直しますか？" : "从头重新尝试这个任务？"}
        message={sideEffects.length === 0 ? repeatText(finished, ja) : ja
          ? `次の操作は結果が確認できていません。やり直すと同じ書き込みが重複する可能性があります：${sideEffects.map(describe).join("、")}。すでに変更されたファイルは自動で元に戻りません。先に「変更を確認」で処理できます。`
          : `以下操作没有确认结果，重新执行可能重复写入：${sideEffects.map(describe).join("、")}。已改动的文件不会自动撤销，可先在“查看改动”中处理。`}
        confirmLabel={ja ? "やり直す" : "重新尝试"}
        cancelLabel={ja ? "キャンセル" : "取消"}
        danger
        onConfirm={() => { setConfirming(false); onRegenerate?.(); }}
        onCancel={() => setConfirming(false)}
      />
    </>
  );
}
