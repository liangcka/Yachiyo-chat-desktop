import type { Locale, RunFailure } from "./chat";
import { copyFor } from "../i18n/messages";

/** 同一份脱敏记录用于界面和本地存储。截断前先清除凭据，避免留下密钥前缀。 */
export function runFailure(code: string, raw: string | undefined, at: number): RunFailure {
  const detail = raw?.trim()
    .replace(/([?&][\w.-]*(?:key|token)=)[^&#\s]*/giu, "$1***")
    .replace(/\bBearer\s+[^\s,;"']+/giu, "Bearer ***")
    .replace(/\bsk-[\w.*~-]+/giu, "***")
    .slice(0, 512);
  return { code, at, ...(detail ? { detail } : {}) };
}

interface FailureDescription {
  title: string;
  action: "settings" | "project" | "context" | "retry" | "none";
}

export function describeRunFailure(failure: RunFailure | undefined, locale: Locale): FailureDescription {
  const ja = locale === "ja-JP";
  const copy = copyFor(locale);
  const code = failure?.code;
  const detail = typeof failure?.detail === "string" ? failure.detail : "";
  // 只识别网关摘要开头的状态行，正文可能包含端口、行号或另一次请求的错误码。
  const status = Number(/^上游返回错误\s+(\d{3})(?=\s|[:：]|$)/u.exec(detail)?.[1]);
  if (code === "WORKSPACE_BUSY" || code === "RUN_ALREADY_ACTIVE") {
    return { action: "retry", title: ja ? "ほかのタスクがこのプロジェクトを使用中です。終了後に再試行してください。" : "其他任务正在使用此项目，请等它结束后重试。" };
  }
  if (code === "WORKSPACE_REQUIRED" || code === "WORKSPACE_UNAVAILABLE") {
    return { action: "project", title: ja ? "プロジェクトフォルダーを選び直してください。" : "项目目录不可用，请重新选择项目。" };
  }
  if (code === "API_KEY_MISSING" || status === 401 || status === 403) {
    return { action: "settings", title: ja ? "API キーが未設定、無効、または権限不足です。" : "API 密钥缺失、无效或权限不足。" };
  }
  if (status === 402 || /insufficient[ _-]+balance|quota|余额不足|额度不足|残高不足/iu.test(detail)) {
    return { action: "settings", title: ja ? "残高または利用枠が不足しています。" : "余额或可用额度不足。" };
  }
  if (/context[ _-]+length|maximum[ _-]+context|context[ _-]+window|上下文超限/iu.test(detail)) {
    return { action: "context", title: ja ? "モデルの上限を超えました。文脈を圧縮するか、新しい会話を始めてください。" : "内容超出模型上限，请压缩上下文或新建对话。" };
  }
  if (status === 404 || /model[ _-]+(?:not[ _-]+found|unavailable)|model\b.*does not exist|模型不存在/iu.test(detail)) {
    return { action: "settings", title: ja ? "指定されたモデルが見つからないか、利用できません。" : "找不到所选模型，或模型不可用。" };
  }
  if (status === 429) {
    return { action: "retry", title: ja ? "リクエストが集中しています。しばらくしてから再試行してください。" : "请求过于频繁，请稍后重试。" };
  }
  if ((status >= 500 && status < 600) || code === "SERVICE_UNAVAILABLE") {
    return { action: "retry", title: ja ? "モデルのサービスを一時的に利用できません。" : "模型服务暂时不可用。" };
  }
  if (/^上游网络错误.*\bhttps?:\/\/(?:localhost|127(?:\.\d+){3}|\[::1\])[:/]/u.test(detail)) {
    return { action: "retry", title: ja ? "この PC のモデルサービスが応答しません。起動しているか確認してください。" : "本机的模型服务没有响应，请确认它已经启动。" };
  }
  if (code === "NETWORK_ERROR" || code === "STREAM_ERROR" || /上游网络错误|上游流读取失败|断流|超时|timed? ?out|disconnected/iu.test(detail)) {
    return { action: "retry", title: ja ? "モデルへの接続が切れたか、タイムアウトしました。" : "与模型服务的连接中断或超时。" };
  }
  if (code === "INVALID_REQUEST") {
    return { action: "none", title: ja ? "リクエストが無効です。入力内容を確認してください。" : "请求无效，请检查输入内容。" };
  }
  if (code === "STORAGE_ERROR") return { action: "none", title: copy.storageFull };
  if (code === "SESSION_REQUIRED") return { action: "none", title: copy.sessionExpired };
  if (code === "DAILY_QUOTA_EXCEEDED") return { action: "none", title: copy.quotaReached };
  return { action: "retry", title: copy.runFailed };
}
