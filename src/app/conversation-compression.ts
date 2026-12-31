import { extractLatestTodos, type ChatMessage, type Locale, type ToolStep } from "../domain/chat";
import { isHistoryMessage, maximumRequestMessages, withOmittedImageNote } from "./request-history";

/** 未压缩历史消息达到该数量时，发送前自动触发增量压缩（为摘要/长期记忆前缀预留槽位） */
export const compressionTriggerUncompressedMessages = maximumRequestMessages - 4;

const TARGET_ARG_KEYS = ["path", "command", "pattern", "url", "query"] as const;
const MAX_TARGET_CHARS = 120;
const MAX_STEP_OUTPUT_CHARS = 220;

function truncateInline(text: string, limit: number): string {
  const compact = text.replace(/\s+/gu, " ").trim();
  if (compact.length <= limit) return compact;
  return `${compact.slice(0, limit)}…`;
}

function extractToolStepTarget(step: ToolStep): string | undefined {
  try {
    const parsed = JSON.parse(step.argumentsJson) as unknown;
    if (typeof parsed !== "object" || parsed === null) return undefined;
    const record = parsed as Record<string, unknown>;
    if (step.name === "todo_write" && Array.isArray(record.todos)) {
      return `${record.todos.length} todos`;
    }
    for (const key of TARGET_ARG_KEYS) {
      const value = record[key];
      if (typeof value === "string" && value.trim().length > 0) {
        return truncateInline(value, MAX_TARGET_CHARS);
      }
    }
  } catch {
    return undefined;
  }
  return undefined;
}

function describeStepStatus(step: ToolStep, locale: Locale): { label: string; isFailureOrIncomplete: boolean } {
  const isJa = locale === "ja-JP";
  if (step.result === undefined) {
    return { label: isJa ? "未完了/中断" : "未完成/中断", isFailureOrIncomplete: true };
  }
  const command = step.result.command;
  if (command !== undefined) {
    const succeeded =
      !step.result.isError &&
      command.endReason === "exited" &&
      (command.exitCode === undefined || command.exitCode === 0);
    const codePart = command.exitCode !== undefined ? `exit=${command.exitCode}` : command.endReason;
    return {
      label: succeeded
        ? isJa
          ? `完了(${codePart})`
          : `完成(${codePart})`
        : isJa
          ? `失敗(${codePart})`
          : `失败(${codePart})`,
      isFailureOrIncomplete: !succeeded,
    };
  }
  if (step.result.declined === true) {
    return { label: isJa ? "ユーザーが拒否、未実行" : "用户拒绝，未执行", isFailureOrIncomplete: true };
  }
  if (step.result.isError) {
    return { label: isJa ? "失敗" : "失败", isFailureOrIncomplete: true };
  }
  return { label: isJa ? "完了" : "完成", isFailureOrIncomplete: false };
}

/** 将包含 toolSteps 的消息序列化为供摘要模型读取的高信息密度文本，避免丢弃工具执行上下文 */
export function formatMessageForCompression(
  message: ChatMessage,
  baseText: string,
  locale: Locale,
  maxToolSectionChars = 2_400,
): string {
  const normalizedBase =
    message.imageId === undefined ? baseText : withOmittedImageNote(baseText, locale);
  const steps = message.toolSteps;
  if (steps === undefined || steps.length === 0 || maxToolSectionChars <= 0) {
    return normalizedBase;
  }

  const header = locale === "ja-JP" ? "[ツール実行記録]" : "[工具执行记录]";
  const baseLines = steps.map((step) => {
    const target = extractToolStepTarget(step);
    const { label } = describeStepStatus(step, locale);
    const rawOutput = step.result?.output ?? step.liveOutput ?? "";
    const excerpt = rawOutput.trim().length > 0 ? truncateInline(rawOutput, MAX_STEP_OUTPUT_CHARS) : "";
    const head = `- ${step.name}${target !== undefined ? ` (${target})` : ""} [${label}]`;
    return { head, withOutput: excerpt.length > 0 ? `${head}: ${excerpt}` : head };
  });

  const fullSection = `${header}\n${baseLines.map((item) => item.withOutput).join("\n")}`;
  const section =
    fullSection.length <= maxToolSectionChars
      ? fullSection
      : truncateInline(`${header}\n${baseLines.map((item) => item.head).join("\n")}`, maxToolSectionChars);

  return normalizedBase.trim().length > 0 ? `${normalizedBase}\n\n${section}` : section;
}

const SNAPSHOT_HEADING: Record<Locale, string> = {
  "zh-CN": "【工具与工程状态快照】",
  "ja-JP": "【ツール・作業状態スナップショット】",
};

/** 从被压缩消息的 toolSteps 中提取确定性工程状态并合并进摘要，确保关键路径/命令/失败状态不因模型遗漏而丢失 */
export function appendPreservedToolState(
  conversationMemory: string,
  compressedMessages: readonly ChatMessage[],
  locale: Locale,
): string {
  const allSteps = compressedMessages.flatMap((message) => message.toolSteps ?? []);
  if (allSteps.length === 0) {
    return conversationMemory;
  }

  const isJa = locale === "ja-JP";
  const fileStates = new Map<string, string>();
  const commandRecords: string[] = [];
  const alertSteps: string[] = [];
  const declinedSteps: string[] = [];
  let completedCount = 0;

  for (const step of allSteps) {
    const target = extractToolStepTarget(step);
    const title = `${step.name}${target !== undefined ? ` (${target})` : ""}`;
    // 用户拒绝的操作没有执行，既不是失败，也没有改动文件
    if (step.result?.declined === true) {
      declinedSteps.push(title);
      continue;
    }
    const { label, isFailureOrIncomplete } = describeStepStatus(step, locale);
    if (!isFailureOrIncomplete) {
      completedCount += 1;
    } else {
      alertSteps.push(`${title}: ${label}`);
    }
    if ((step.name === "edit_file" || step.name === "write_file") && target !== undefined) {
      fileStates.set(target.replace(/\\/gu, "/"), label);
    }
    if (step.name === "run_command" && target !== undefined) {
      commandRecords.push(`${target} -> ${label}`);
    }
  }

  const details: string[] = [
    isJa
      ? `- ツール実行数: 全 ${allSteps.length} 件（完了 ${completedCount}、失敗/未完了 ${alertSteps.length}${declinedSteps.length > 0 ? `、ユーザーが拒否 ${declinedSteps.length}` : ""}）`
      : `- 工具调用统计：共 ${allSteps.length} 步（完成 ${completedCount}，失败/未完成 ${alertSteps.length}${declinedSteps.length > 0 ? `，用户拒绝 ${declinedSteps.length}` : ""}）`,
  ];
  if (fileStates.size > 0) {
    const filesText = [...fileStates.entries()]
      .slice(-12)
      .map(([file, state]) => `${file} [${state}]`)
      .join("；");
    details.push(isJa ? `- 変更ファイル: ${filesText}` : `- 涉及文件变更：${filesText}`);
  }
  if (commandRecords.length > 0) {
    const commandsText = commandRecords.slice(-8).join("；");
    details.push(isJa ? `- コマンド履歴: ${commandsText}` : `- 命令执行结果：${commandsText}`);
  }
  if (alertSteps.length > 0) {
    const alertsText = [...new Set(alertSteps)].slice(-8).join("；");
    details.push(isJa ? `- 要確認・失敗ステップ: ${alertsText}` : `- 失败/未完成步骤：${alertsText}`);
  }
  if (declinedSteps.length > 0) {
    const declinedText = [...new Set(declinedSteps)].slice(-8).join("；");
    details.push(isJa ? `- ユーザーが拒否し、実行していない操作: ${declinedText}` : `- 用户拒绝、没有执行的操作：${declinedText}`);
  }
  const latestTodos = extractLatestTodos(compressedMessages);
  const openTodos = latestTodos?.filter((item) => item.status !== "completed") ?? [];
  if (openTodos.length > 0) {
    const todoText = openTodos
      .slice(0, 6)
      .map((item) => `[${item.status}] ${truncateInline(item.content, 60)}`)
      .join("；");
    details.push(isJa ? `- 未完了タスク: ${todoText}` : `- 未完成待办：${todoText}`);
  }

  const snapshotBlock = `${SNAPSHOT_HEADING[locale]}\n${details.join("\n")}`;
  const headingIndex = conversationMemory.indexOf(SNAPSHOT_HEADING[locale]);
  const cleanBase =
    headingIndex >= 0 ? conversationMemory.slice(0, headingIndex).trimEnd() : conversationMemory.trimEnd();
  return cleanBase.length > 0 ? `${cleanBase}\n\n${snapshotBlock}` : snapshotBlock;
}

/** 解析压缩请求的双区块输出；模型未按格式输出时整体降级为会话记忆 */
export function parseCompressionOutput(text: string): { conversationMemory: string; userProfile?: string } {
  const memoryMatch = text.match(/<conversation_memory>([\s\S]*?)<\/conversation_memory>/i);
  const profileMatch = text.match(/<user_profile>([\s\S]*?)<\/user_profile>/i);
  const conversationMemory = memoryMatch?.[1]?.trim() ?? "";
  if (conversationMemory.length > 0) {
    const userProfile = profileMatch?.[1]?.trim();
    return {
      conversationMemory,
      ...(userProfile !== undefined && userProfile.length > 0 ? { userProfile } : {}),
    };
  }
  return { conversationMemory: text.trim() };
}

/** 压缩指令：要求保留工程与工具执行状态、核心事实并提炼长期用户画像 */
export const compressionInstruction: Record<"zh-CN" | "ja-JP", string> = {
  "zh-CN": `请整理以上内容，输出以下两个区块，不要输出其他内容：

<conversation_memory>
合并【已有记忆摘要】、最新对话及 [工具执行记录]，输出更新后的完整会话记忆，按以下结构组织（未涉及工程操作时对应分节可简写）：
【任务目标与核心事实】用户诉求、关键需求约束、双方确认的重要事实与双方约定
【已完成操作与文件变更】已调用的关键工具（文件读写、编辑、命令、检索等）、修改过的文件路径与核心变更结论
【验证与未决事项】已运行的构建/测试/命令验证结果与退出码、失败报错线索、待办或尚未解决的问题
【用户习惯与上下文】彩叶表现出的偏好、协作习惯、关系状态及关键交互节点
旧记忆中仍然有效的内容，以及工具记录里的文件路径、命令结果与失败状态必须保留，不得遗漏或臆造。
</conversation_memory>

<user_profile>
从对话中提炼用户「酒寄彩叶」的长期画像（称呼、喜好、技术偏好与习惯、重要经历等），与【现有用户画像】合并去重后输出完整版本；没有新增内容时原样输出既有画像。
</user_profile>`,
  "ja-JP": `以上の内容を整理し、次の2つのブロックのみを出力してください：

<conversation_memory>
【既存の記憶要約】、最新の会話、および [ツール実行記録] を統合し、更新後の完全な会話メモリーを以下の構成で出力してください（作業を伴わない会話では該当節を簡潔に記してください）：
【タスク目標と核心的事実】依頼内容、制約条件、両者が確認した重要事実・約束事項
【実施済み操作とファイル変更】実行した主要ツール（ファイル操作・コマンド・検索等）、変更したファイルパスと変更内容
【検証状況と残課題】テスト・ビルド・コマンドの結果や終了コード、エラーの手掛かり、未解決事項・残タスク
【ユーザーの好みと文脈】彩葉の好み・習慣・関係性および会話の重要な節目
古い記憶で今も有効な内容や、ツール記録内のファイルパス・実行結果・失敗状態は省略や捏造せず必ず残してください。
</conversation_memory>

<user_profile>
会話からユーザー「酒寄彩葉」の長期プロフィール（呼び名、好み、技術的な指向・習慣、大切な出来事など）を抽出し、【既存のユーザープロフィール】と統合・重複排除した完全版を出力してください。追加情報がない場合は既存のプロフィールをそのまま出力してください。
</user_profile>`,
};

/** 仅统计压缩边界之后（未被摘要取代）的 eligible 消息数 */
export function countUncompressedMessages(messages: ChatMessage[], compressedUpTo?: number): number {
  return messages.filter(
    (message) =>
      isHistoryMessage(message) &&
      (compressedUpTo === undefined || message.createdAt > compressedUpTo),
  ).length;
}
