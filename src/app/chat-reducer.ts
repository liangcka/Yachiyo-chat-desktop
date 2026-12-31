import type {
  AgentRunRecord,
  CancellationRecord,
  ChatMessage,
  ChatSource,
  Conversation,
  Locale,
  MessageContentSegment,
  PendingOperationRecord,
  RunFailure,
  RunNoteRecord,
  RunRecoveryRecord,
  StoredImage,
  SupplementRecord,
  TokenUsage,
  ToolStep,
} from "../domain/chat";

export type ChatPhase = "loading" | "idle" | "streaming" | "offline" | "error" | "compressing";

export interface ChatState {
  phase: ChatPhase;
  activeConversation?: Conversation;
  messages: ChatMessage[];
  locale: Locale;
  pendingImage?: StoredImage;
  errorCode?: string;
  /** 区分消息上的错误与独立的加载、存储错误，即使错误码相同。 */
  errorMessageId?: string;
  errorDetail?: string;
  /** 跨会话共享的用户长期记忆（压缩时从对话中提炼，新对话也可见） */
  userMemory?: string;
  /**
   * 流式增量暂存槽位：delta/thought-delta 只写入这里（O(1)），不重建 messages 数组；
   * 终态动作（completed/stopped/failed）再把全文折叠回对应消息并清空槽位。
   */
  streaming?: { messageId: string; text?: string; thought?: string; contentSegments?: ReadonlyArray<MessageContentSegment> };
  /** 当前窗口之前是否还有更早历史（UI 窗口化上翻加载入口） */
  hasMoreHistory?: boolean;
  /** Agent 工具权限审批中卡片（同一时刻至多一个，等待用户批准/拒绝） */
  pendingPermission?: {
    messageId: string;
    requestId: string;
    toolName: string;
    argumentsJson: string;
    /** 申请审批的工具调用；旧网关缺省时按工具名与参数匹配步骤 */
    callId?: string;
    /** 桌面操控或协助干预附加的风险分级元数据 */
    meta?: unknown;
  };
}

export type ChatAction =
  | {
      type: "loaded";
      conversation: Conversation;
      messages: ChatMessage[];
      locale: Locale;
      userMemory?: string;
      hasMoreHistory?: boolean;
    }
  | { type: "load-failed"; errorCode: string }
  | { type: "send-started"; user?: ChatMessage; assistant: ChatMessage }
  | { type: "delta"; messageId: string; text: string; contentSegments?: ReadonlyArray<MessageContentSegment> }
  | { type: "thought-delta"; messageId: string; text: string; contentSegments?: ReadonlyArray<MessageContentSegment> }
  | { type: "sources-received"; messageId: string; sources: ReadonlyArray<ChatSource> }
  | { type: "completed"; messageId: string; usage?: TokenUsage; latencyMs?: number; contentSegments?: ReadonlyArray<MessageContentSegment>; contentStartedAtMs?: number; loopStopped?: boolean }
  | { type: "stopped"; messageId: string; latencyMs?: number; contentSegments?: ReadonlyArray<MessageContentSegment>; cancellation?: CancellationRecord }
  | { type: "failed"; messageId: string; failure: RunFailure; latencyMs?: number; contentSegments?: ReadonlyArray<MessageContentSegment> }
  | { type: "connectivity-changed"; online: boolean }
  | {
      type: "conversation-selected";
      conversation: Conversation;
      messages: ChatMessage[];
      hasMoreHistory?: boolean;
      /** 切回一个仍在后台运行的会话 */
      running?: boolean;
      /** 保留待发送的图片：它是在新建这个会话期间添加的 */
      keepImage?: boolean;
      pendingPermission?: ChatState["pendingPermission"];
    }
  | { type: "locale-changed"; locale: Locale }
  | { type: "pending-image-changed"; image?: StoredImage }
  | { type: "clear-error" }
  | { type: "compress-started" }
  | {
      type: "context-compressed";
      summary: string;
      compressedUpTo?: number;
      compressedUpToId?: string;
      userMemory?: string;
    }
  | { type: "user-memory-updated"; memory: string }
  | { type: "messages-reverted"; messages: ChatMessage[] }
  | { type: "load-earlier-loaded"; messages: ChatMessage[] }
  | {
      type: "tool-call";
      messageId: string;
      call: Omit<ToolStep, "result">;
      contentSegments?: ReadonlyArray<MessageContentSegment>;
    }
  | {
      type: "tool-result";
      messageId: string;
      callId: string;
      result: NonNullable<ToolStep["result"]>;
    }
  | {
      type: "permission-requested";
      messageId: string;
      requestId: string;
      toolName: string;
      argumentsJson: string;
      callId?: string;
      meta?: unknown;
    }
  | { type: "tool-output"; messageId: string; callId: string; liveOutput: string }
  | { type: "run-cancelling"; messageId: string; pending?: ReadonlyArray<PendingOperationRecord> }
  | { type: "run-waiting"; messageId: string; pending: ReadonlyArray<PendingOperationRecord> }
  | { type: "supplements-changed"; messageId: string; supplements: ReadonlyArray<SupplementRecord> }
  | { type: "run-reconnecting"; messageId: string; reconnecting: boolean }
  | { type: "run-notes-changed"; messageId: string; runNotes: ReadonlyArray<RunNoteRecord> }
  | { type: "recovery-changed"; messageId: string; recovery: RunRecoveryRecord }
  /** 接回网关中仍在执行（或刚结束、事件仍可回填）的运行：消息回到运行中，由回填的事件重建 */
  | { type: "run-reattached"; message: ChatMessage }
  /** 应用重启后发现的运行结局：替换残留的运行中消息 */
  | { type: "run-recovered"; message: ChatMessage }
  | { type: "permission-resolved"; requestId: string; approved: boolean }
  | { type: "conversation-renamed"; conversationId: string; title: string }
  | { type: "conversation-workspace-bound"; conversationId: string; workspace: string | null }
  | { type: "run-started"; messageId: string; run: AgentRunRecord };

export const initialChatState: ChatState = {
  locale: "zh-CN",
  messages: [],
  phase: "loading",
};

function updateMessage(
  messages: ChatMessage[],
  id: string,
  update: (message: ChatMessage) => ChatMessage,
): ChatMessage[] {
  return messages.map((message) => (message.id === id ? update(message) : message));
}

/** 终态折叠：把流式槽位中累积的正文/思考一次性写回目标消息（仅当槽位属于该消息且有内容时） */
function foldStreamedContent(state: ChatState, messageId: string): { message?: ChatMessage } & Record<"streaming", undefined> {
  const streaming = state.streaming;
  if (
    streaming === undefined ||
    streaming.messageId !== messageId ||
    (streaming.text === undefined && streaming.thought === undefined)
  ) {
    return { streaming: undefined };
  }
  const target = state.messages.find((message) => message.id === messageId);
  if (target === undefined) return { streaming: undefined };
  return {
    message: {
      ...target,
      ...(streaming.text !== undefined ? { text: target.text + streaming.text } : {}),
      thought: ((target.thought ?? "") + (streaming.thought ?? "")) || undefined,
      ...(streaming.contentSegments !== undefined ? { contentSegments: streaming.contentSegments } : {}),
    },
    streaming: undefined,
  };
}

/** 把折叠结果作为字段覆盖并入终态消息更新 */
function streamedFields(folded: { message?: ChatMessage }): Partial<ChatMessage> {
  return folded.message !== undefined
    ? { text: folded.message.text, thought: folded.message.thought,
        ...(folded.message.contentSegments !== undefined ? { contentSegments: folded.message.contentSegments } : {}) }
    : {};
}

/** 流式增量写入槽位（O(1)）；槽位缺失时惰性创建（要求目标消息存在），归属不符则忽略 */
function appendStreamDelta(
  state: ChatState,
  messageId: string,
  field: "text" | "thought",
  text: string,
  contentSegments?: ReadonlyArray<MessageContentSegment>,
): ChatState {
  const streaming = state.streaming;
  if (streaming !== undefined && streaming.messageId !== messageId) return state;
  if (
    streaming === undefined &&
    !state.messages.some((message) => message.id === messageId && message.status === "streaming")
  ) {
    return state;
  }
  const base = streaming ?? { messageId };
  const accumulated = (field === "text" ? base.text : base.thought) ?? "";
  return {
    ...state,
    streaming:
      field === "text"
        ? { ...base, text: accumulated + text, contentSegments }
        : { ...base, thought: accumulated + text, contentSegments },
  };
}

function withoutWaiting(message: ChatMessage): ChatMessage {
  const rest = { ...message };
  delete rest.waitingFor;
  return rest;
}

export function chatReducer(state: ChatState, action: ChatAction): ChatState {
  switch (action.type) {
    case "loaded":
      return {
        activeConversation: action.conversation,
        locale: action.locale,
        messages: action.messages,
        phase: "idle",
        streaming: undefined,
        userMemory: action.userMemory,
        hasMoreHistory: action.hasMoreHistory,
      };
    case "load-failed":
      return { ...state, errorCode: action.errorCode, errorDetail: undefined, errorMessageId: undefined, phase: "error" };
    case "send-started":
      return {
        ...state,
        errorCode: undefined,
        errorDetail: undefined,
        errorMessageId: undefined,
        messages: [...state.messages, ...(action.user === undefined ? [] : [action.user]), action.assistant],
        // 只撤下随这条消息发出的图片；重新生成时、或提交之后才添加的图片仍在输入框里
        pendingImage: state.pendingImage?.id === action.user?.imageId ? undefined : state.pendingImage,
        pendingPermission: undefined,
        phase: "streaming",
        streaming: undefined,
      };
    case "delta":
      return appendStreamDelta(state, action.messageId, "text", action.text, action.contentSegments);
    case "thought-delta":
      return appendStreamDelta(state, action.messageId, "thought", action.text, action.contentSegments);
    case "sources-received":
      if (!state.messages.some((message) => message.id === action.messageId)) return state;
      return {
        ...state,
        messages: updateMessage(state.messages, action.messageId, (message) => ({
          ...message,
          sources: action.sources,
        })),
      };
    case "completed": {
      const folded = foldStreamedContent(state, action.messageId);
      return {
        ...state,
        messages: updateMessage(state.messages, action.messageId, (message) => ({
          ...withoutWaiting(message),
          ...streamedFields(folded),
          ...(action.contentSegments !== undefined ? { contentSegments: action.contentSegments } : {}),
          status: "complete" as const,
          ...(action.contentStartedAtMs !== undefined ? { contentStartedAtMs: action.contentStartedAtMs } : {}),
          ...(action.usage !== undefined ? { usage: action.usage } : {}),
          ...(action.latencyMs !== undefined ? { latencyMs: action.latencyMs } : {}),
          ...(action.loopStopped === true ? { loopStopped: true } : {}),
        })),
        streaming: folded.streaming,
        phase: state.phase === "offline" ? "offline" : "idle",
      };
    }
    case "stopped": {
      const folded = foldStreamedContent(state, action.messageId);
      return {
        ...state,
        // 流程终止后 Rust 侧 gate 已取消 pending，前端同步丢弃权限卡片避免残留死卡
        pendingPermission: undefined,
        messages: updateMessage(state.messages, action.messageId, (message) => {
          const rest = withoutWaiting(message);
          delete rest.cancelRequested;
          delete rest.cancelPending;
          return {
            ...rest,
            ...streamedFields(folded),
            ...(action.contentSegments !== undefined ? { contentSegments: action.contentSegments } : {}),
            status: "stopped" as const,
            interrupted: true,
            ...(action.latencyMs !== undefined ? { latencyMs: action.latencyMs } : {}),
            ...(action.cancellation !== undefined ? { cancellation: action.cancellation } : {}),
          };
        }),
        streaming: folded.streaming,
        phase: state.phase === "offline" ? "offline" : "idle",
      };
    }
    case "failed": {
      const folded = foldStreamedContent(state, action.messageId);
      return {
        ...state,
        errorCode: action.failure.code,
        errorDetail: action.failure.detail,
        errorMessageId: action.messageId,
        // 运行失败即终态，权限审批不可能再有回填，卡片随之失效须清除
        pendingPermission: undefined,
        messages: updateMessage(state.messages, action.messageId, (message) => ({
          ...withoutWaiting(message),
          ...streamedFields(folded),
          ...(action.contentSegments !== undefined ? { contentSegments: action.contentSegments } : {}),
          status: "failed" as const,
          failure: action.failure,
          ...(action.latencyMs !== undefined ? { latencyMs: action.latencyMs } : {}),
        })),
        streaming: folded.streaming,
        phase: "error",
      };
    }
    case "connectivity-changed":
      if (!action.online) return { ...state, phase: "offline" };
      if (state.phase !== "offline") return state;
      return state.errorCode === undefined
        ? { ...state, phase: "idle" }
        : { ...state, phase: "error" };
    case "conversation-selected":
      return {
        activeConversation: action.conversation,
        errorCode: undefined,
        errorDetail: undefined,
        errorMessageId: undefined,
        locale: action.conversation.locale,
        messages: action.messages,
        pendingImage: action.keepImage === true ? state.pendingImage : undefined,
        pendingPermission: action.pendingPermission,
        phase: action.running === true ? "streaming" : "idle",
        streaming: undefined,
        hasMoreHistory: action.hasMoreHistory,
        // 长期记忆跨会话共享，切换会话时必须保留，否则新会话的请求会丢掉记忆前缀
        userMemory: state.userMemory,
      };
    case "conversation-renamed":
      if (
        state.activeConversation === undefined ||
        state.activeConversation.id !== action.conversationId
      ) {
        return state;
      }
      return {
        ...state,
        activeConversation: {
          ...state.activeConversation,
          title: action.title,
        },
      };
    case "locale-changed":
      return {
        ...state,
        activeConversation:
          state.activeConversation === undefined
            ? undefined
            : { ...state.activeConversation, locale: action.locale },
        locale: action.locale,
      };
    case "pending-image-changed":
      return { ...state, pendingImage: action.image };
    case "clear-error":
      return {
        ...state,
        errorCode: undefined,
        errorDetail: undefined,
        errorMessageId: undefined,
        phase: state.phase === "error" || state.phase === "compressing" ? "idle" : state.phase,
      };
    case "compress-started":
      return { ...state, phase: "compressing", errorCode: undefined, errorDetail: undefined, errorMessageId: undefined };
    case "context-compressed":
      return {
        ...state,
        activeConversation:
          state.activeConversation === undefined
            ? undefined
            : {
                ...state.activeConversation,
                summary: action.summary,
                ...(action.compressedUpTo !== undefined
                  ? { compressedUpTo: action.compressedUpTo }
                  : {}),
                ...(action.compressedUpToId !== undefined
                  ? { compressedUpToId: action.compressedUpToId }
                  : {}),
              },
        phase: "idle",
        ...(action.userMemory !== undefined ? { userMemory: action.userMemory } : {}),
      };
    case "user-memory-updated":
      return { ...state, userMemory: action.memory };
    case "messages-reverted":
      return {
        ...state,
        errorCode: undefined,
        errorDetail: undefined,
        errorMessageId: undefined,
        messages: action.messages,
        phase: state.phase === "offline" ? "offline" : "idle",
        streaming: undefined,
      };
    case "load-earlier-loaded":
      // 前插更早历史；若流式槽位仍指向旧窗口消息则一并清掉（防御性，正常不会发生）
      if (action.messages.length === 0) return state;
      return {
        ...state,
        messages: [...action.messages, ...state.messages],
        streaming:
          state.streaming !== undefined &&
          !state.messages.some((message) => message.id === state.streaming?.messageId)
            ? undefined
            : state.streaming,
      };
    case "tool-call":
      if (!state.messages.some((message) => message.id === action.messageId)) return state;
      return {
        ...state,
        streaming: state.streaming?.messageId === action.messageId
          ? { ...state.streaming, contentSegments: action.contentSegments }
          : state.streaming,
        messages: updateMessage(state.messages, action.messageId, (message) => ({
          ...message,
          ...(action.contentSegments !== undefined ? { contentSegments: action.contentSegments } : {}),
          toolSteps: [
            ...(message.toolSteps ?? []),
            { ...action.call },
          ],
        })),
      };
    case "tool-result":
      if (!state.messages.some((message) => message.id === action.messageId)) return state;
      return {
        ...state,
        messages: updateMessage(state.messages, action.messageId, (message) => ({
          ...message,
          toolSteps: (message.toolSteps ?? []).map((step) => {
            if (step.id !== action.callId) return step;
            const rest: { -readonly [K in keyof ToolStep]: ToolStep[K] } = { ...step };
            delete rest.liveOutput;
            return { ...rest, result: action.result };
          }),
        })),
      };
    case "permission-requested":
      if (!state.messages.some((message) => message.id === action.messageId)) return state;
      return {
        ...state,
        pendingPermission: {
          messageId: action.messageId,
          requestId: action.requestId,
          toolName: action.toolName,
          argumentsJson: action.argumentsJson,
          ...(action.callId !== undefined ? { callId: action.callId } : {}),
          ...(action.meta !== undefined ? { meta: action.meta } : {}),
        },
      };
    case "tool-output":
      if (!state.messages.some((message) => message.id === action.messageId)) return state;
      return {
        ...state,
        messages: updateMessage(state.messages, action.messageId, (message) => ({
          ...message,
          toolSteps: (message.toolSteps ?? []).map((step) =>
            step.id === action.callId && step.result === undefined ? { ...step, liveOutput: action.liveOutput } : step,
          ),
        })),
      };
    case "run-cancelling":
      if (!state.messages.some((message) => message.id === action.messageId)) return state;
      return {
        ...state,
        // 取消后审批不再有效，权限卡随之移除
        pendingPermission: undefined,
        messages: updateMessage(state.messages, action.messageId, (message) => ({
          ...message,
          cancelRequested: true,
          ...(action.pending !== undefined ? { cancelPending: action.pending } : {}),
        })),
      };
    case "run-reconnecting":
      if (!state.messages.some((message) => message.id === action.messageId)) return state;
      return {
        ...state,
        messages: updateMessage(state.messages, action.messageId, (message) => {
          if (action.reconnecting) return { ...message, reconnecting: true };
          const rest = { ...message };
          delete rest.reconnecting;
          return rest;
        }),
      };
    case "run-notes-changed":
      if (!state.messages.some((message) => message.id === action.messageId)) return state;
      return {
        ...state,
        messages: updateMessage(state.messages, action.messageId, (message) => ({ ...message, runNotes: action.runNotes })),
      };
    case "recovery-changed":
      if (!state.messages.some((message) => message.id === action.messageId)) return state;
      return {
        ...state,
        messages: updateMessage(state.messages, action.messageId, (message) => ({ ...message, recovery: action.recovery })),
      };
    case "run-reattached":
      if (!state.messages.some((message) => message.id === action.message.id)) return state;
      return {
        ...state,
        phase: "streaming",
        streaming: undefined,
        messages: updateMessage(state.messages, action.message.id, () => action.message),
      };
    case "run-recovered":
      if (!state.messages.some((message) => message.id === action.message.id)) return state;
      return { ...state, messages: updateMessage(state.messages, action.message.id, () => action.message) };
    case "supplements-changed":
      if (!state.messages.some((message) => message.id === action.messageId)) return state;
      return {
        ...state,
        messages: updateMessage(state.messages, action.messageId, (message) => ({ ...message, supplements: action.supplements })),
      };
    case "run-waiting":
      if (!state.messages.some((message) => message.id === action.messageId)) return state;
      return {
        ...state,
        messages: updateMessage(state.messages, action.messageId, (message) =>
          action.pending.length > 0 ? { ...message, waitingFor: action.pending } : withoutWaiting(message),
        ),
      };
    case "permission-resolved":
      return state.pendingPermission?.requestId === action.requestId
        ? { ...state, pendingPermission: undefined }
        : state;
    case "conversation-workspace-bound":
      if (state.activeConversation?.id !== action.conversationId) return state;
      return { ...state, activeConversation: { ...state.activeConversation, workspace: action.workspace } };
    case "run-started":
      if (!state.messages.some((message) => message.id === action.messageId)) return state;
      return {
        ...state,
        messages: updateMessage(state.messages, action.messageId, (message) => ({ ...message, run: action.run })),
      };
  }
}
