import type { ChatMessage, ToolStep } from "./chat";
import { DEFAULT_MODEL_CONTEXT_WINDOW_TOKENS } from "./llm";

/** 请求层的文本容量上限；压缩与用量提示采用同一边界。 */
export const REQUEST_CHARACTER_BUDGET = 24_000;

const CHARS_PER_TOKEN = 2.2;
const WEB_BASE_SYSTEM_TOKENS = 1_200;
const WEB_BASE_TOOLS_TOKENS = 600;
/** 对齐 src-tauri/src/gateway/prompt.rs agent_role_prompt() + 工具准则实测长度（~10.5k 字符） */
const DESKTOP_BASE_SYSTEM_TOKENS = Math.ceil(10_500 / CHARS_PER_TOKEN);
const DESKTOP_WORKSPACE_CONTEXT_TOKENS = Math.ceil(750 / CHARS_PER_TOKEN);
/** 对齐 src-tauri/src/tools/mod.rs get_agent_tools_schema() JSON Schema 实测长度（~7.5k 字符） */
const DESKTOP_BASE_TOOLS_TOKENS = Math.ceil(7_500 / CHARS_PER_TOKEN);
const DESKTOP_WEB_SEARCH_TOOLS_TOKENS = Math.ceil(900 / CHARS_PER_TOKEN);
const WEB_SEARCH_OVERHEAD_TOKENS = 300;
const FILE_REFERENCE_ESTIMATE_CHARS = 800;

const FILE_REFERENCE_PATTERN =
  /(?:^|[\s([{<"'、，。；：！？（）「」『』【】《》])@(?:"([^"\r\n]+)"|([^\s@"'()（）「」『』【】《》，。；：！？]+))/gu;

/** 统计文本中有效的 @file 引用去重个数（与文件引用展开器规则一致） */
export function countFileReferences(text: string): number {
  if (!text.includes("@")) return 0;
  const seen = new Set<string>();
  for (const match of text.matchAll(FILE_REFERENCE_PATTERN)) {
    const raw = match[1] ?? match[2];
    if (raw === undefined) continue;
    if (match[1] === undefined && !raw.includes(".") && !raw.includes("/") && !/^[A-Z][A-Z0-9_-]+$/u.test(raw)) {
      continue;
    }
    seen.add(raw.replace(/\\/gu, "/"));
  }
  return seen.size;
}

/** 统计单条消息内 Agent 工具步骤（参数与结果文本）占用的字符数 */
export function toolStepsCharacters(toolSteps?: ReadonlyArray<ToolStep>): number {
  if (toolSteps === undefined || toolSteps.length === 0) return 0;
  return toolSteps.reduce(
    (sum, step) => sum + step.argumentsJson.length + (step.result?.output.length ?? step.liveOutput?.length ?? 0),
    0,
  );
}

function messageCharacters(message: ChatMessage, includeFileReferenceEstimate = false): number {
  const fileRefChars = includeFileReferenceEstimate ? countFileReferences(message.text) * FILE_REFERENCE_ESTIMATE_CHARS : 0;
  return message.text.length + (message.imageId !== undefined ? 2_200 : 0) + toolStepsCharacters(message.toolSteps) + fileRefChars;
}

export function contextCharacters(messages: readonly ChatMessage[], compressedUpTo?: number, summary = ""): number {
  return (
    summary.length +
    messages
      .filter((message) => compressedUpTo === undefined || message.createdAt > compressedUpTo)
      .reduce((total, message) => total + messageCharacters(message, false), 0)
  );
}

export function shouldCompressContext(messages: readonly ChatMessage[], compressedUpTo?: number, summary = ""): boolean {
  return contextCharacters(messages, compressedUpTo, summary) >= REQUEST_CHARACTER_BUDGET * 0.75;
}

export interface ContextBreakdownInput {
  readonly messages: readonly ChatMessage[];
  readonly compressedUpTo?: number;
  readonly summary?: string;
  readonly contextLimit?: number;
  readonly isDesktop?: boolean;
  readonly activeSkills?: ReadonlyArray<{ readonly content: string }>;
  readonly userMemory?: string;
  readonly webSearch?: boolean;
  readonly hasWorkspace?: boolean;
}

export interface ContextBreakdown {
  readonly systemTokens: number;
  readonly toolsTokens: number;
  readonly messageTokens: number;
  readonly usedTokens: number;
  readonly percent: number;
  readonly contextWindow: number;
}

function estimateTokensFromChars(chars: number): number {
  return chars <= 0 ? 0 : Math.ceil(chars / CHARS_PER_TOKEN);
}

/** 统一估算上下文用量：桌面端按网关系统提示词/工具 Schema/@文件与厂商实测 promptTokens 校准，Web 端按请求字符预算换算 */
export function estimateContextBreakdown({
  messages,
  compressedUpTo,
  summary = "",
  contextLimit,
  isDesktop = false,
  activeSkills,
  userMemory,
  webSearch = false,
  hasWorkspace = false,
}: ContextBreakdownInput): ContextBreakdown {
  const isModelWindowMode = isDesktop || (contextLimit !== undefined && contextLimit > REQUEST_CHARACTER_BUDGET);
  const defaultLimit = isDesktop
    ? DEFAULT_MODEL_CONTEXT_WINDOW_TOKENS
    : WEB_BASE_SYSTEM_TOKENS + WEB_BASE_TOOLS_TOKENS + estimateTokensFromChars(REQUEST_CHARACTER_BUDGET);
  const contextWindow = Math.max(1, contextLimit ?? defaultLimit);

  const memoryTokens =
    userMemory !== undefined && userMemory.trim().length > 0 ? estimateTokensFromChars(userMemory.trim().length) : 0;
  const skillsTokens = (activeSkills ?? []).reduce(
    (sum, skill) => sum + estimateTokensFromChars(skill.content.length),
    0,
  );

  const systemTokens = isModelWindowMode
    ? DESKTOP_BASE_SYSTEM_TOKENS + (hasWorkspace ? DESKTOP_WORKSPACE_CONTEXT_TOKENS : 0) + memoryTokens
    : WEB_BASE_SYSTEM_TOKENS + memoryTokens;

  const toolsTokens = isModelWindowMode
    ? DESKTOP_BASE_TOOLS_TOKENS + (webSearch ? DESKTOP_WEB_SEARCH_TOOLS_TOKENS : 0) + skillsTokens
    : WEB_BASE_TOOLS_TOKENS + (webSearch ? WEB_SEARCH_OVERHEAD_TOKENS : 0) + skillsTokens;

  const uncompressed = messages.filter(
    (message) => compressedUpTo === undefined || message.createdAt > compressedUpTo,
  );

  let messageChars = summary.length;
  for (const message of uncompressed) {
    messageChars += messageCharacters(message, isModelWindowMode);
    if (isModelWindowMode && message.role === "assistant" && message.thought !== undefined) {
      messageChars += message.thought.length;
    }
  }
  const estimatedMessageTokens = estimateTokensFromChars(messageChars);

  // 若近期一次回复带有上游实测 promptTokens，则按真实输入消耗 + 之后新增消息增量进行校准
  let latestUsageIndex = -1;
  let latestPromptTokens: number | undefined;
  for (let index = uncompressed.length - 1; index >= 0; index -= 1) {
    const candidate = uncompressed[index];
    if (candidate?.role === "assistant" && candidate.usage?.promptTokens !== undefined) {
      latestUsageIndex = index;
      latestPromptTokens = candidate.usage.promptTokens;
      break;
    }
  }

  let messageTokens = estimatedMessageTokens;
  let usedTokens = systemTokens + toolsTokens + messageTokens;
  if (latestPromptTokens !== undefined) {
    let postUsageChars = 0;
    for (let index = latestUsageIndex + 1; index < uncompressed.length; index += 1) {
      const candidate = uncompressed[index];
      if (candidate !== undefined) {
        postUsageChars += messageCharacters(candidate, isModelWindowMode);
      }
    }
    const calibratedUsed = latestPromptTokens + estimateTokensFromChars(postUsageChars);
    if (calibratedUsed > usedTokens) {
      usedTokens = calibratedUsed;
      messageTokens = Math.max(estimatedMessageTokens, calibratedUsed - systemTokens - toolsTokens);
    }
  }

  const percent = Math.min(100, Math.max(1, Math.round((usedTokens / contextWindow) * 100)));
  return {
    systemTokens,
    toolsTokens,
    messageTokens,
    usedTokens,
    percent,
    contextWindow,
  };
}
