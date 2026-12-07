import type { ChatMessage } from "../../domain/chat";
import { parseMcpToolName } from "../../services/mcp-manager";

/**
 * 只把真正操作鼠标、键盘与窗口的工具视为电脑控制；截图、窗口列表、元素检查与 shell 等只读或另有权限卡片的工具不算。
 * 兼容内置 `mcp__windows_mcp__*` 与第三方 Windows 控制 MCP 的常见命名（`windows_click`、`windows-type`）。
 */
const CONTROL_ACTIONS: ReadonlySet<string> = new Set([
  "click",
  "right_click",
  "drag",
  "type",
  "move",
  "scroll",
  "shortcut",
  "clipboard",
  "multiselect",
  "multiedit",
  "app",
]);

function controlAction(toolName: string): string {
  const parsed = parseMcpToolName(toolName);
  const base = parsed.isMcp && parsed.originalToolName ? parsed.originalToolName : toolName;
  return base.toLowerCase().replace(/^(?:mcp_)?(?:windows[-_])?/u, "");
}

export function isComputerControlTool(toolName: string): boolean {
  return CONTROL_ACTIONS.has(controlAction(toolName));
}

export type ComputerRiskTier = "low" | "medium" | "high" | "assist";

export type ComputerRiskReason =
  | "first_takeover"
  | "high_risk_shortcut"
  | "password_field"
  | "elevated_window"
  | "system_boundary"
  | "app_close"
  | "uipi_blocked"
  | "visual_stall";

export interface ComputerPermissionMeta {
  readonly kind: "computer_control";
  readonly riskTier: ComputerRiskTier;
  readonly riskReasons: readonly ComputerRiskReason[];
  readonly actionSummary: string;
  readonly intent: string;
  readonly targetLabel?: string;
  readonly coordinates?: { readonly x: number; readonly y: number };
  readonly windowTitle?: string;
  readonly isPassword: boolean;
  readonly allowSessionToggle: boolean;
  readonly sessionAutoEnabled: boolean;
  readonly detail?: string;
}

const VALID_RISK_TIERS: ReadonlySet<string> = new Set(["low", "medium", "high", "assist"]);
const VALID_RISK_REASONS: ReadonlySet<string> = new Set([
  "first_takeover",
  "high_risk_shortcut",
  "password_field",
  "elevated_window",
  "system_boundary",
  "app_close",
  "uipi_blocked",
  "visual_stall",
]);

/** 严格校验网关 SSE 下发的桌面风控元数据，非法或版本不匹配时安全降级为通用卡片 */
export function parseComputerPermissionMeta(raw: unknown): ComputerPermissionMeta | null {
  if (typeof raw !== "object" || raw === null) return null;
  const obj = raw as Record<string, unknown>;
  if (obj.kind !== "computer_control") return null;
  if (typeof obj.riskTier !== "string" || !VALID_RISK_TIERS.has(obj.riskTier)) return null;
  if (typeof obj.actionSummary !== "string" || typeof obj.intent !== "string") return null;

  const reasons = Array.isArray(obj.riskReasons)
    ? obj.riskReasons.filter((r): r is ComputerRiskReason => typeof r === "string" && VALID_RISK_REASONS.has(r))
    : [];

  let coordinates: { x: number; y: number } | undefined;
  if (typeof obj.coordinates === "object" && obj.coordinates !== null) {
    const coords = obj.coordinates as Record<string, unknown>;
    if (
      typeof coords.x === "number" &&
      Number.isFinite(coords.x) &&
      typeof coords.y === "number" &&
      Number.isFinite(coords.y)
    ) {
      coordinates = { x: Math.round(coords.x), y: Math.round(coords.y) };
    }
  }

  return {
    kind: "computer_control",
    riskTier: obj.riskTier as ComputerRiskTier,
    riskReasons: reasons,
    actionSummary: obj.actionSummary,
    intent: obj.intent,
    ...(typeof obj.targetLabel === "string" && obj.targetLabel.trim() ? { targetLabel: obj.targetLabel } : {}),
    ...(coordinates !== undefined ? { coordinates } : {}),
    ...(typeof obj.windowTitle === "string" && obj.windowTitle.trim() ? { windowTitle: obj.windowTitle } : {}),
    isPassword: obj.isPassword === true,
    allowSessionToggle: obj.allowSessionToggle === true,
    sessionAutoEnabled: obj.sessionAutoEnabled === true,
    ...(typeof obj.detail === "string" && obj.detail.trim() ? { detail: obj.detail } : {}),
  };
}

export interface ComputerControlSession {
  /** 等待审批或人工接管协助：状态条保留，鼠标交还给用户 */
  readonly paused: boolean;
  readonly status?: string;
  readonly pauseReason?: string;
  readonly detail?: string;
  readonly actionSummary?: string;
  readonly sessionAutoApprove?: boolean;
}

/**
 * 控制会话：本次运行中一旦执行过电脑控制动作就成立，一直持续到运行结束。
 * 中途的元素检查、窗口列表与模型思考都不中断会话，遮罩不会在两步之间闪断
 */
export function deriveControlSession(input: {
  readonly messages: readonly ChatMessage[];
  readonly running: boolean;
  readonly awaitingPermission: boolean;
}): ComputerControlSession | null {
  if (!input.running) return null;
  const last = input.messages[input.messages.length - 1];
  if (last === undefined || last.role !== "assistant") return null;
  const controlling = last.toolSteps?.some((step) => isComputerControlTool(step.name)) ?? false;
  return controlling ? { paused: input.awaitingPermission } : null;
}
