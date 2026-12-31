import { isDesktopApp } from "./app-platform";
import { apiFetch } from "./api-origins";

export interface QuickEntryPreferences {
  enabled: boolean;
  shortcut: string;
  clipboard: boolean;
  windowTitle: boolean;
}

export interface QuickEntryStatus {
  preferences: QuickEntryPreferences;
  activeShortcut: string | null;
  issue: "invalid" | "conflict" | "unavailable" | null;
  contextSupported: boolean;
}

export interface QuickEntryContext {
  clipboard: string | null;
  windowTitle: string | null;
}

async function invokeDesktop<T>(command: string, args?: Record<string, unknown>): Promise<T> {
  const { invoke } = await import("@tauri-apps/api/core");
  return invoke<T>(command, args);
}

export const quickEntryBridge = {
  status: () => invokeDesktop<QuickEntryStatus>("get_quick_entry_status"),
  save: (preferences: QuickEntryPreferences) =>
    invokeDesktop<QuickEntryStatus>("set_quick_entry_preferences", { preferences }),
  open: () => invokeDesktop<void>("open_quick_entry"),
  hide: () => invokeDesktop<void>("hide_quick_entry"),
  context: () => invokeDesktop<QuickEntryContext>("get_quick_entry_context"),
  submit: (prompt: string) => invokeDesktop<void>("submit_quick_entry", { prompt }),
  take: (id: number) => invokeDesktop<string | null>("take_quick_entry", { id }),
  finish: (id: number, accepted: boolean) => invokeDesktop<void>("finish_quick_entry", { id, accepted }),
  async listenForFocus(callback: () => void): Promise<() => void> {
    const { listen } = await import("@tauri-apps/api/event");
    return listen("quick-entry-focus", callback);
  },
  async listenForSubmission(callback: (id: number) => void): Promise<() => void> {
    const { listen } = await import("@tauri-apps/api/event");
    return listen<number>("quick-entry-submit", ({ payload }) => callback(payload));
  },
};

export const desktopDiagnosticsBridge = {
  preview: () => invokeDesktop<string>("preview_desktop_diagnostics"),
  exportZip: () => invokeDesktop<boolean>("export_desktop_diagnostics"),
  reportRenderFailure: () => invokeDesktop<void>("record_desktop_render_failure"),
};

export interface ToolExecutionResult {
  output: string;
  isError?: boolean;
}

/** UI 文件树的结构化目录条目（对应 Rust `WorkspaceEntry`） */
export interface WorkspaceEntry {
  name: string;
  isDir: boolean;
}

/** 更新检查原始结果（对应 Rust `UpdateInfo`；仓库尚无正式版时 latestTag 为 null） */
export interface DesktopUpdateInfo {
  currentVersion: string;
  latestTag: string | null;
  releaseUrl: string | null;
}

/** 查询当前版本与 GitHub 最新正式版；非桌面端或网络失败返回 undefined */
export async function checkDesktopUpdate(): Promise<DesktopUpdateInfo | undefined> {
  if (!isDesktopApp()) return undefined;
  try {
    const { invoke } = await import("@tauri-apps/api/core");
    return await invoke<DesktopUpdateInfo>("check_for_update");
  } catch {
    return undefined;
  }
}

export interface ComputerControlState {
  supported: boolean;
  enabled: boolean;
  /** 不支持时的原因（如非 Windows 系统） */
  reason: string | null;
}

/** 电脑控制插件状态；非桌面端或调用失败返回 undefined */
export async function getComputerControlState(): Promise<ComputerControlState | undefined> {
  if (!isDesktopApp()) return undefined;
  try {
    const { invoke } = await import("@tauri-apps/api/core");
    return await invoke<ComputerControlState>("get_computer_control_state");
  } catch {
    return undefined;
  }
}

export async function setComputerControlEnabled(enabled: boolean): Promise<boolean> {
  if (!isDesktopApp()) return false;
  try {
    const { invoke } = await import("@tauri-apps/api/core");
    await invoke("set_computer_control_enabled", { enabled });
    return true;
  } catch {
    return false;
  }
}

export async function getDesktopWorkspaceRoot(): Promise<string | undefined> {
  if (!isDesktopApp()) return undefined;
  try {
    const { invoke } = await import("@tauri-apps/api/core");
    const root = await invoke<string | null>("get_workspace_root");
    return root && root.trim().length > 0 ? root : undefined;
  } catch {
    return undefined;
  }
}

/** 原生切换项目的结果：成功时 path 为原生层校验后的规范路径（关闭项目时为 null） */
export type WorkspaceSwitchResult =
  | { ok: true; path: string | null }
  | { ok: false; error: string };

/**
 * 原生切换项目。桌面端以原生层返回的规范路径作为项目身份；
 * Web 端没有本地执行能力，项目只是界面上的标识，按原样接受。
 */
export async function setDesktopWorkspaceRoot(path: string): Promise<WorkspaceSwitchResult> {
  const requested = path.trim();
  if (!isDesktopApp()) return { ok: true, path: requested.length > 0 ? requested : null };
  try {
    const { invoke } = await import("@tauri-apps/api/core");
    const canonical = await invoke<string | null>("set_workspace_root", { path: requested });
    return { ok: true, path: canonical ?? null };
  } catch (error) {
    return { ok: false, error: String(error) };
  }
}

/**
 * 界面发起的工具调用。工作区必须显式给出：编辑器标签、审阅与终端各自属于某个项目，
 * 不跟随界面当前选中的项目；null 表示不针对任何项目（读取只接受绝对路径）。
 */
export async function executeDesktopAgentTool(
  name: string,
  args: Record<string, unknown>,
  workspace: string | null,
): Promise<ToolExecutionResult> {
  if (!isDesktopApp()) {
    return { output: "Desktop agent runtime not available in web mode", isError: true };
  }
  try {
    const { invoke } = await import("@tauri-apps/api/core");
    const output = await invoke<string>("execute_agent_tool", { name, arguments: args, workspace });
    return { output, isError: false };
  } catch (error) {
    return { output: String(error), isError: true };
  }
}

/** 文件树懒加载：列出工作区某目录的结构化条目（目录优先 + 名称排序由 Rust 侧保证） */
export async function listWorkspaceEntries(workspace: string, path: string): Promise<WorkspaceEntry[] | undefined> {
  if (!isDesktopApp()) return undefined;
  try {
    const { invoke } = await import("@tauri-apps/api/core");
    return await invoke<WorkspaceEntry[]>("list_workspace_entries", { workspace, path });
  } catch {
    return undefined;
  }
}

/** 快速检索工作区文件（用于 @ 引用文件模糊搜索浮层） */
export async function searchWorkspaceFiles(
  workspace: string | null,
  query?: string,
  limit?: number,
): Promise<string[] | undefined> {
  if (!isDesktopApp() || workspace === null) return undefined;
  try {
    const { invoke } = await import("@tauri-apps/api/core");
    return await invoke<string[]>("search_workspace_files", { workspace, query, limit });
  } catch {
    return undefined;
  }
}

export interface WorkspaceFileList {
  files: string[];
  /** 文件过多，清单不完整 */
  truncated: boolean;
}

/** 工作区文件清单（遵循忽略规则），供按名字打开文件时在界面侧即时筛选 */
export async function listWorkspaceFiles(workspace: string): Promise<WorkspaceFileList | undefined> {
  if (!isDesktopApp()) return undefined;
  try {
    const { invoke } = await import("@tauri-apps/api/core");
    return await invoke<WorkspaceFileList>("list_workspace_files", { workspace });
  } catch {
    return undefined;
  }
}

export interface ContentQuery {
  text: string;
  caseSensitive: boolean;
  wholeWord: boolean;
  regex: boolean;
}

/** 一处匹配：行列从 1 起算；start / end 是匹配在 text（该行摘录）中的位置 */
export interface ContentMatch {
  line: number;
  column: number;
  endColumn: number;
  text: string;
  start: number;
  end: number;
}

export interface ContentFile {
  path: string;
  matches: ContentMatch[];
}

export interface ContentSummary {
  matches: number;
  files: number;
  /** 达到上限，实际匹配可能更多 */
  limited: boolean;
}

/** 搜索工作区内容，结果按文件逐批返回；再次调用会中止上一次搜索，空查询只用于中止 */
export async function searchWorkspaceContent(
  workspace: string,
  query: ContentQuery,
  onFiles: (files: ContentFile[]) => void,
): Promise<ContentSummary | { error: string }> {
  if (!isDesktopApp()) return { error: "仅桌面版支持搜索项目内容" };
  try {
    const { Channel, invoke } = await import("@tauri-apps/api/core");
    return await invoke<ContentSummary>("search_workspace_content", { workspace, query, onFiles: new Channel(onFiles) });
  } catch (error) {
    return { error: String(error) };
  }
}

/** 弹出原生系统文件夹选择器（对标 "Open workspace" 对话框） */
export async function pickDesktopFolder(title = "Open workspace"): Promise<string | undefined> {
  if (!isDesktopApp()) return undefined;
  try {
    const { invoke } = await import("@tauri-apps/api/core");
    const res = await invoke<string | null>("pick_folder", { title });
    return res ?? undefined;
  } catch {
    return undefined;
  }
}

/** 有未保存的文件或正在运行的任务时打开：之后的退出请求会先通过 onExitRequested 交给界面确认 */
export async function setExitGuard(active: boolean): Promise<void> {
  if (!isDesktopApp()) return;
  try {
    await invokeDesktop("set_exit_guard", { active });
  } catch {
    /* 设置失败时按没有需要确认的内容处理 */
  }
}

/** 守卫打开时，用户从标题栏、Alt+F4、任务栏或托盘请求退出 */
export async function onExitRequested(callback: () => void): Promise<() => void> {
  if (!isDesktopApp()) return () => {};
  try {
    const { listen } = await import("@tauri-apps/api/event");
    return await listen("exit-requested", callback);
  } catch {
    return () => {};
  }
}

/** 退出桌面应用；confirmed 表示用户已经确认，不再询问。浏览器端优雅降级 */
export async function exitDesktopApp(confirmed = false): Promise<boolean> {
  if (isDesktopApp()) {
    try {
      const { invoke } = await import("@tauri-apps/api/core");
      await invoke("exit_app", { confirmed });
      return true;
    } catch {
      try {
        const { getCurrentWindow } = await import("@tauri-apps/api/window");
        await getCurrentWindow().close();
        return true;
      } catch {
        return false;
      }
    }
  }

  // Web 浏览器环境降级尝试
  if (typeof window !== "undefined") {
    try {
      window.close();
      return true;
    } catch {
      return false;
    }
  }
  return false;
}

/** 在系统默认外部独立浏览器中打开链接（避免在 IDE 内置视图或应用内打开） */
export async function openExternalUrl(url: string): Promise<boolean> {
  if (isDesktopApp()) {
    try {
      const { invoke } = await import("@tauri-apps/api/core");
      await invoke("open_external_url", { url });
      return true;
    } catch {
      /* 静默降级至普通新窗口打开 */
    }
  }

  if (typeof window !== "undefined") {
    try {
      const win = window.open(url, "_blank", "noopener,noreferrer");
      return win !== null;
    } catch {
      return false;
    }
  }
  return false;
}

/** 最小化桌面窗口 */
export async function minimizeDesktopWindow(): Promise<boolean> {
  if (isDesktopApp()) {
    try {
      const { getCurrentWindow } = await import("@tauri-apps/api/window");
      await getCurrentWindow().minimize();
      return true;
    } catch {
      try {
        const { invoke } = await import("@tauri-apps/api/core");
        await invoke("minimize_window");
        return true;
      } catch {
        return false;
      }
    }
  }
  return false;
}

/** 切换桌面窗口最大化 / 还原 */
export async function toggleMaximizeDesktopWindow(): Promise<boolean> {
  if (isDesktopApp()) {
    try {
      const { getCurrentWindow } = await import("@tauri-apps/api/window");
      await getCurrentWindow().toggleMaximize();
      return true;
    } catch {
      try {
        const { invoke } = await import("@tauri-apps/api/core");
        await invoke("toggle_maximize_window");
        return true;
      } catch {
        return false;
      }
    }
  }
  return false;
}

/** 查询桌面窗口是否处于最大化状态 */
export async function isDesktopWindowMaximized(): Promise<boolean> {
  if (isDesktopApp()) {
    try {
      const { getCurrentWindow } = await import("@tauri-apps/api/window");
      return await getCurrentWindow().isMaximized();
    } catch {
      try {
        const { invoke } = await import("@tauri-apps/api/core");
        return await invoke<boolean>("is_window_maximized");
      } catch {
        return false;
      }
    }
  }
  return false;
}

/** 关闭桌面窗口 */
export async function closeDesktopWindow(): Promise<boolean> {
  return exitDesktopApp();
}

export type ControlOverlayStatus =
  | "idle"
  | "running"
  | "paused_permission"
  | "paused_takeover"
  | "paused_uipi"
  | "paused_stalled";

/** 电脑控制遮罩与 HUD 的同步状态；paused 表示人工接管、等待审批或协助干预期间交还鼠标 */
export interface ControlOverlayState {
  active: boolean;
  paused: boolean;
  status?: ControlOverlayStatus;
  pauseReason?: string;
  detail?: string;
  actionSummary?: string;
  sessionAutoApprove?: boolean;
}

/** 显示系统级全屏控制遮罩；后端对相同状态去重 */
export async function showControlOverlay(paused: boolean): Promise<boolean> {
  if (!isDesktopApp()) return false;
  try {
    const { invoke } = await import("@tauri-apps/api/core");
    await invoke("show_control_overlay", { paused });
    return true;
  } catch {
    return false;
  }
}

/** 隐藏系统级全屏控制遮罩 */
export async function hideControlOverlay(): Promise<boolean> {
  if (!isDesktopApp()) return false;
  try {
    const { invoke } = await import("@tauri-apps/api/core");
    await invoke("hide_control_overlay");
    return true;
  } catch {
    return false;
  }
}

/** 遮罩窗口加载时拉取当前状态，补上加载前错过的推送 */
export async function getControlOverlayState(): Promise<ControlOverlayState | null> {
  if (!isDesktopApp()) return null;
  try {
    const { invoke } = await import("@tauri-apps/api/core");
    return await invoke<ControlOverlayState>("get_control_overlay_state");
  } catch {
    return null;
  }
}

/** 订阅后端推送的遮罩状态变化 */
export async function onControlOverlayStateChange(
  callback: (state: ControlOverlayState) => void,
): Promise<() => void> {
  if (!isDesktopApp()) return () => {};
  try {
    const { listen } = await import("@tauri-apps/api/event");
    return await listen<ControlOverlayState>("control_state_change", (event) => callback(event.payload));
  } catch {
    return () => {};
  }
}

/** 遮罩客户区内的光标位置（包含物理像素偏移与按当前显示器 DPI 换算后的 CSS 逻辑像素） */
export interface OverlayCursorPosition {
  x: number;
  y: number;
  logicalX?: number;
  logicalY?: number;
}

/** 订阅后端推送的光标位置，用于渲染跟随动作的独立光标 */
export async function onOverlayCursorMove(
  callback: (position: OverlayCursorPosition) => void,
): Promise<() => void> {
  if (!isDesktopApp()) return () => {};
  try {
    const { listen } = await import("@tauri-apps/api/event");
    return await listen<OverlayCursorPosition>("control_cursor_move", (event) => callback(event.payload));
  } catch {
    return () => {};
  }
}

/** 监听后端检测到全局 Esc / 急停组合键或 HUD 急停按钮广播的取消控制事件 */
export async function onEmergencyStopControl(callback: () => void): Promise<() => void> {
  if (!isDesktopApp()) return () => {};
  try {
    const { listen } = await import("@tauri-apps/api/event");
    const unlisten = await listen("emergency_stop_control", () => {
      callback();
    });
    return unlisten;
  } catch {
    return () => {};
  }
}

/** 订阅后端推送的点击/动作坐标事件，驱动透明遮罩上的非干扰涟漪反馈 */
export async function onOverlayCursorAction(
  callback: (position: OverlayCursorPosition) => void,
): Promise<() => void> {
  if (!isDesktopApp()) return () => {};
  try {
    const { listen } = await import("@tauri-apps/api/event");
    return await listen<OverlayCursorPosition>("control_cursor_action", (event) => callback(event.payload));
  } catch {
    return () => {};
  }
}

/** 悬浮 HUD 点击红色「急停」按钮：立即释放键鼠修饰键并中止控制会话 */
export async function controlHudEmergencyStop(): Promise<boolean> {
  if (!isDesktopApp()) return false;
  try {
    const { invoke } = await import("@tauri-apps/api/core");
    await invoke("control_hud_emergency_stop");
    return true;
  } catch {
    return false;
  }
}

/** 悬浮 HUD 点击「继续」按钮：解除物理接管/协助暂停并恢复运行 */
export async function controlHudResume(): Promise<boolean> {
  if (!isDesktopApp()) return false;
  try {
    const { invoke } = await import("@tauri-apps/api/core");
    await invoke("control_hud_resume");
    return true;
  } catch {
    return false;
  }
}

/** 悬浮 HUD 点击「中止」按钮：拒绝继续并中止当前控制运行 */
export async function controlHudAbort(): Promise<boolean> {
  if (!isDesktopApp()) return false;
  try {
    const { invoke } = await import("@tauri-apps/api/core");
    await invoke("control_hud_abort");
    return true;
  } catch {
    return false;
  }
}

/** 在「每步确认（默认安全档）」与「本次控制会话自动放行（仅中风险常规交互）」间切换 */
export async function toggleComputerControlSessionAuto(enabled: boolean): Promise<boolean> {
  if (!isDesktopApp()) return false;
  try {
    const { invoke } = await import("@tauri-apps/api/core");
    return await invoke<boolean>("toggle_computer_control_session_auto", { enabled });
  } catch {
    return false;
  }
}

/** 已放行到 asset 协议的本地文件 */
export interface AssetFile {
  path: string;
  name: string;
  size: number;
}

/** 放行本地文件到 asset 协议；目录、相对路径与不存在的文件不会出现在结果里 */
export async function allowAssetFiles(paths: string[]): Promise<AssetFile[]> {
  if (!isDesktopApp() || paths.length === 0) return [];
  try {
    const { invoke } = await import("@tauri-apps/api/core");
    return await invoke<AssetFile[]>("allow_asset_files", { paths });
  } catch {
    return [];
  }
}

/** 本地文件对应的 asset 协议地址，需先经 allowAssetFiles 放行才能读取 */
export async function assetUrl(path: string): Promise<string> {
  const { convertFileSrc } = await import("@tauri-apps/api/core");
  return convertFileSrc(path);
}

export type DesktopFileDropEvent = { type: "enter"; paths: string[] } | { type: "leave" } | { type: "drop"; paths: string[] };

/**
 * 订阅系统文件拖入窗口。webview 的原生拖放默认开启，HTML5 drop 收不到系统文件，
 * 只能从这里拿到文件路径
 */
export async function onDesktopFileDrop(callback: (event: DesktopFileDropEvent) => void): Promise<() => void> {
  if (!isDesktopApp()) return () => {};
  try {
    const { getCurrentWebview } = await import("@tauri-apps/api/webview");
    return await getCurrentWebview().onDragDropEvent(({ payload }) => {
      if (payload.type === "enter" || payload.type === "drop") callback({ type: payload.type, paths: payload.paths });
      else if (payload.type === "leave") callback({ type: "leave" });
    });
  } catch {
    return () => {};
  }
}

/** 界面读取的文件版本：完整原文与版本摘要；lossless 为 false 时不是 UTF-8，只能只读查看或整体替换 */
export interface WorkspaceFileView {
  present: boolean;
  content: string;
  digest?: string;
  lossless: boolean;
  bom: boolean;
}

export type FileWriteResult = { ok: true; digest: string | null } | { ok: false; conflict: boolean; error: string };

/** 冲突错误以固定前缀返回，界面据此提示重新加载而不是笼统失败 */
const VERSION_CONFLICT = "FILE_VERSION_CONFLICT";

function writeFailure(error: unknown): { ok: false; conflict: boolean; error: string } {
  const message = String(error);
  return { ok: false, conflict: message.includes(VERSION_CONFLICT), error: message.replace(`${VERSION_CONFLICT}: `, "") };
}

export async function readWorkspaceFile(workspace: string, path: string): Promise<WorkspaceFileView | { error: string }> {
  if (!isDesktopApp()) return { error: "Desktop runtime not available in web mode" };
  try {
    const { invoke } = await import("@tauri-apps/api/core");
    return await invoke<WorkspaceFileView>("read_workspace_file", { workspace, path });
  } catch (error) {
    return { error: String(error) };
  }
}

/** 界面写入：当前版本必须与 expectedDigest 一致，否则返回冲突且不覆盖 */
export async function writeWorkspaceFile(
  workspace: string,
  path: string,
  content: string,
  expectedDigest: string | undefined,
  bom?: boolean,
): Promise<FileWriteResult> {
  if (!isDesktopApp()) return { ok: false, conflict: false, error: "Desktop runtime not available in web mode" };
  try {
    const { invoke } = await import("@tauri-apps/api/core");
    const digest = await invoke<string | null>("write_workspace_file", { workspace, path, content, expectedDigest: expectedDigest ?? null, bom });
    return { ok: true, digest };
  } catch (error) {
    return writeFailure(error);
  }
}

export type RunChangeKind = "added" | "modified" | "deleted";
export type RunChangeState = "agent" | "reviewed" | "reverted" | "conflict";

/** 运行改动账本中的一个文件（对应 Rust `RunFileChange`） */
export interface RunFileChange {
  path: string;
  kind: RunChangeKind;
  state: RunChangeState;
  source: "file_tool" | "command";
  calls: string[];
  baseline: { present: boolean; digest?: string };
  /** 运行写入的版本 */
  agent: { present: boolean; digest?: string };
  current: { present: boolean; digest?: string };
}

export interface RunChangeContent {
  change: RunFileChange;
  baseline: WorkspaceFileView;
  current: WorkspaceFileView;
}

export async function listRunChanges(workspace: string, runId: string): Promise<RunFileChange[] | { error: string }> {
  if (!isDesktopApp()) return [];
  try {
    const { invoke } = await import("@tauri-apps/api/core");
    return await invoke<RunFileChange[]>("list_run_changes", { workspace, runId });
  } catch (error) {
    return { error: String(error) };
  }
}

export async function readRunChange(workspace: string, runId: string, path: string): Promise<RunChangeContent | { error: string }> {
  if (!isDesktopApp()) return { error: "Desktop runtime not available in web mode" };
  try {
    const { invoke } = await import("@tauri-apps/api/core");
    return await invoke<RunChangeContent>("read_run_change", { workspace, runId, path });
  } catch (error) {
    return { error: String(error) };
  }
}

export type RunChangeResult = { ok: true; change: RunFileChange } | { ok: false; conflict: boolean; error: string };

async function runChangeAction(command: string, args: Record<string, unknown>): Promise<RunChangeResult> {
  if (!isDesktopApp()) return { ok: false, conflict: false, error: "Desktop runtime not available in web mode" };
  try {
    const { invoke } = await import("@tauri-apps/api/core");
    return { ok: true, change: await invoke<RunFileChange>(command, args) };
  } catch (error) {
    return writeFailure(error);
  }
}

/** 撤销运行对某文件的改动：content 缺省时整体恢复改动前版本，否则写入按所选块合并后的文本 */
export function revertRunChange(workspace: string, runId: string, path: string, expectedDigest: string | undefined, content?: string): Promise<RunChangeResult> {
  return runChangeAction("revert_run_change", { workspace, runId, path, content: content ?? null, expectedDigest: expectedDigest ?? null });
}

export type RunChangesResult = { ok: true; changes: RunFileChange[] } | { ok: false; conflict: boolean; error: string };

/** 整体撤销多个文件：原生层先核对全部版本，再按“修改 → 删除 → 新增”的顺序恢复 */
export async function revertRunChanges(
  workspace: string,
  runId: string,
  items: ReadonlyArray<{ path: string; expectedDigest: string | undefined }>,
): Promise<RunChangesResult> {
  if (!isDesktopApp()) return { ok: false, conflict: false, error: "Desktop runtime not available in web mode" };
  try {
    const { invoke } = await import("@tauri-apps/api/core");
    const payload = items.map((item) => ({ path: item.path, expectedDigest: item.expectedDigest ?? null }));
    return { ok: true, changes: await invoke<RunFileChange[]>("revert_run_changes", { workspace, runId, items: payload }) };
  } catch (error) {
    return writeFailure(error);
  }
}

export function keepRunChange(workspace: string, runId: string, path: string, expectedDigest: string | undefined): Promise<RunChangeResult> {
  return runChangeAction("keep_run_change", { workspace, runId, path, expectedDigest: expectedDigest ?? null });
}

/** 撤销之后反悔：恢复为运行写入的版本 */
export function restoreRunChange(workspace: string, runId: string, path: string, expectedDigest: string | undefined): Promise<RunChangeResult> {
  return runChangeAction("restore_run_change", { workspace, runId, path, expectedDigest: expectedDigest ?? null });
}

/** 已持久化保存的永久工具授权规则（对应 Rust `PersistedApprovalRule`） */
export interface PersistedApprovalRule {
  id: string;
  toolName: string;
  workspace?: string | null;
  summary: string;
  createdAt: number;
}

function isPersistedApprovalRule(value: unknown): value is PersistedApprovalRule {
  if (value === null || typeof value !== "object") return false;
  const record = value as Record<string, unknown>;
  return (
    typeof record.id === "string" &&
    typeof record.toolName === "string" &&
    typeof record.summary === "string" &&
    typeof record.createdAt === "number" &&
    (record.workspace === undefined || record.workspace === null || typeof record.workspace === "string")
  );
}

/** 读取桌面网关已持久化的永久授权规则列表 */
export async function listPersistedApprovals(): Promise<PersistedApprovalRule[] | { error: string }> {
  if (!isDesktopApp()) return [];
  try {
    const res = await apiFetch("/api/agent/approvals", { method: "GET" });
    if (!res.ok) return { error: `HTTP ${res.status}` };
    const body: unknown = await res.json();
    const rawRules =
      body !== null && typeof body === "object" && "rules" in body && Array.isArray(body.rules)
        ? body.rules
        : [];
    return rawRules.filter(isPersistedApprovalRule);
  } catch (error) {
    return { error: String(error) };
  }
}

/** 撤销单条已持久化的永久授权规则 */
export async function revokePersistedApproval(id: string): Promise<boolean> {
  if (!isDesktopApp()) return false;
  try {
    const res = await apiFetch(`/api/agent/approvals/${encodeURIComponent(id)}`, { method: "DELETE" });
    return res.ok;
  } catch {
    return false;
  }
}

/** 清空所有已持久化的永久授权规则 */
export async function clearPersistedApprovals(): Promise<boolean> {
  if (!isDesktopApp()) return false;
  try {
    const res = await apiFetch("/api/agent/approvals", { method: "DELETE" });
    return res.ok;
  } catch {
    return false;
  }
}

export type McpTransportType = "stdio" | "sse" | "streamable_http";

/** 内置电脑控制的服务 ID：由桌面端进程内原生执行，启停在设置「插件」页，不在 MCP 面板中展示 */
export const BUILTIN_DESKTOP_CONTROL_ID = "windows_mcp";

export interface McpTransportStdio {
  type: "stdio";
  command: string;
  args: string[];
  env?: Record<string, string>;
}

export interface McpTransportSse {
  type: "sse";
  url: string;
  headers?: Record<string, string>;
}

export interface McpTransportStreamableHttp {
  type: "streamable_http";
  url: string;
  headers?: Record<string, string>;
}

export type McpTransportConfig =
  | McpTransportStdio
  | McpTransportSse
  | McpTransportStreamableHttp;

export interface McpServerConfig {
  id: string;
  name: string;
  description?: string;
  enabled: boolean;
  transport: McpTransportConfig;
}

export interface McpTool {
  name: string;
  description?: string;
  inputSchema: {
    type?: string;
    properties?: Record<string, unknown>;
    required?: string[];
    [key: string]: unknown;
  };
}

export type McpConnectionState = "connected" | "connecting" | "error" | "disabled";

export interface McpServerStatus {
  config: McpServerConfig;
  state: McpConnectionState;
  is_online: boolean;
  tool_count: number;
  tools: McpTool[];
  last_error?: string | null;
  stderr_logs: string[];
  reconnect_attempts: number;
  last_connected_at?: number | null;
}

export interface McpActionResult {
  success: boolean;
  status?: McpServerStatus;
  error?: string;
}

/** 获取所有已配置的 MCP 服务列表 */
export async function listMcpServers(): Promise<McpServerConfig[]> {
  if (isDesktopApp()) {
    try {
      const { invoke } = await import("@tauri-apps/api/core");
      return await invoke<McpServerConfig[]>("list_mcp_servers");
    } catch (e) {
      console.warn("Tauri list_mcp_servers 调用失败，回退到 HTTP API:", e);
    }
  }

  try {
    const res = await apiFetch("/api/mcp/servers", { method: "GET" });
    if (!res.ok) return [];
    const data = (await res.json()) as { servers?: McpServerConfig[] };
    return data.servers ?? [];
  } catch {
    return [];
  }
}

/** 批量获取全部 MCP 服务的实时连接状态、工具清单与 stderr 诊断日志 */
export async function listMcpServerStatuses(): Promise<McpServerStatus[]> {
  if (isDesktopApp()) {
    try {
      const { invoke } = await import("@tauri-apps/api/core");
      return await invoke<McpServerStatus[]>("list_mcp_server_statuses");
    } catch (e) {
      console.warn("Tauri list_mcp_server_statuses 调用失败，回退到 HTTP API:", e);
    }
  }

  try {
    const res = await apiFetch("/api/mcp/statuses", { method: "GET" });
    if (!res.ok) return [];
    const data = (await res.json()) as { statuses?: McpServerStatus[] };
    return data.statuses ?? [];
  } catch {
    return [];
  }
}

/** 获取单个 MCP 服务的连接状态快照与 stderr 日志 */
export async function getMcpServerStatus(id: string): Promise<McpServerStatus | null> {
  if (isDesktopApp()) {
    try {
      const { invoke } = await import("@tauri-apps/api/core");
      return await invoke<McpServerStatus>("get_mcp_server_status", { id });
    } catch (e) {
      console.warn("Tauri get_mcp_server_status 调用失败，回退到 HTTP API:", e);
    }
  }

  try {
    const res = await apiFetch(`/api/mcp/servers/${encodeURIComponent(id)}/status`, {
      method: "GET",
    });
    if (!res.ok) return null;
    const data = (await res.json()) as { status?: McpServerStatus };
    return data.status ?? null;
  } catch {
    return null;
  }
}

/** 保存或更新单个 MCP 服务配置 */
export async function saveMcpServer(config: McpServerConfig): Promise<boolean> {
  if (isDesktopApp()) {
    try {
      const { invoke } = await import("@tauri-apps/api/core");
      await invoke("save_mcp_server", { config });
      return true;
    } catch (e) {
      console.warn("Tauri save_mcp_server 失败，尝试 HTTP API:", e);
    }
  }

  try {
    const res = await apiFetch("/api/mcp/servers", {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify(config),
    });
    return res.ok;
  } catch {
    return false;
  }
}

/** 删除 MCP 服务并清理活动连接 */
export async function deleteMcpServer(id: string): Promise<boolean> {
  if (isDesktopApp()) {
    try {
      const { invoke } = await import("@tauri-apps/api/core");
      await invoke("delete_mcp_server", { id });
      return true;
    } catch (e) {
      console.warn("Tauri delete_mcp_server 失败，尝试 HTTP API:", e);
    }
  }

  try {
    const res = await apiFetch(`/api/mcp/servers/${encodeURIComponent(id)}`, {
      method: "DELETE",
    });
    return res.ok;
  } catch {
    return false;
  }
}

/** 启用或禁用 MCP 服务 */
export async function toggleMcpServer(id: string, enabled: boolean): Promise<boolean> {
  if (isDesktopApp()) {
    try {
      const { invoke } = await import("@tauri-apps/api/core");
      await invoke("toggle_mcp_server", { id, enabled });
      return true;
    } catch (e) {
      console.warn("Tauri toggle_mcp_server 失败，尝试 HTTP API:", e);
    }
  }

  try {
    const res = await apiFetch(`/api/mcp/servers/${encodeURIComponent(id)}/toggle`, {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify({ enabled }),
    });
    return res.ok;
  } catch {
    return false;
  }
}

/** 测试连接 MCP 服务配置并探测工具清单 */
export async function testMcpServer(
  config: McpServerConfig,
): Promise<{ success: boolean; tools?: McpTool[]; error?: string }> {
  if (isDesktopApp()) {
    try {
      const { invoke } = await import("@tauri-apps/api/core");
      const tools = await invoke<McpTool[]>("test_mcp_server", { config });
      return { success: true, tools };
    } catch (error) {
      return { success: false, error: String(error) };
    }
  }

  try {
    const res = await apiFetch("/api/mcp/test", {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify(config),
    });
    const data = (await res.json()) as { success: boolean; tools?: McpTool[]; error?: string };
    return data;
  } catch (error) {
    return { success: false, error: String(error) };
  }
}

/** 手动强制重连指定 MCP 服务并返回最新运行态 */
export async function reconnectMcpServer(id: string): Promise<McpActionResult> {
  if (isDesktopApp()) {
    try {
      const { invoke } = await import("@tauri-apps/api/core");
      const status = await invoke<McpServerStatus>("reconnect_mcp_server", { id });
      return { success: status.state === "connected", status, error: status.last_error ?? undefined };
    } catch (error) {
      return { success: false, error: String(error) };
    }
  }

  try {
    const res = await apiFetch(`/api/mcp/servers/${encodeURIComponent(id)}/reconnect`, {
      method: "POST",
    });
    const data = (await res.json()) as McpActionResult;
    if (!res.ok) {
      return { success: false, error: data.error ?? `HTTP ${res.status}` };
    }
    return {
      success: data.status ? data.status.state === "connected" : data.success,
      status: data.status,
      error: data.status?.last_error ?? data.error,
    };
  } catch (error) {
    return { success: false, error: String(error) };
  }
}

/** 刷新指定 MCP 服务的工具列表并更新缓存 */
export async function refreshMcpServerTools(id: string): Promise<McpActionResult> {
  if (isDesktopApp()) {
    try {
      const { invoke } = await import("@tauri-apps/api/core");
      const status = await invoke<McpServerStatus>("refresh_mcp_server_tools", { id });
      return { success: status.state === "connected", status, error: status.last_error ?? undefined };
    } catch (error) {
      return { success: false, error: String(error) };
    }
  }

  try {
    const res = await apiFetch(`/api/mcp/servers/${encodeURIComponent(id)}/refresh-tools`, {
      method: "POST",
    });
    const data = (await res.json()) as McpActionResult;
    if (!res.ok) {
      return { success: false, error: data.error ?? `HTTP ${res.status}` };
    }
    return {
      success: data.status ? data.status.state === "connected" : data.success,
      status: data.status,
      error: data.status?.last_error ?? data.error,
    };
  } catch (error) {
    return { success: false, error: String(error) };
  }
}

/** 从 Claude Desktop 兼容 JSON 中导入配置 */
export async function importClaudeMcpConfig(
  jsonStr: string,
): Promise<{ success: boolean; count?: number; error?: string }> {
  if (isDesktopApp()) {
    try {
      const { invoke } = await import("@tauri-apps/api/core");
      const count = await invoke<number>("import_claude_mcp_config", { json: jsonStr });
      return { success: true, count };
    } catch (error) {
      return { success: false, error: String(error) };
    }
  }

  try {
    const res = await apiFetch("/api/mcp/import", {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify({ json: jsonStr }),
    });
    const data = (await res.json()) as { success: boolean; count?: number; error?: string };
    return data;
  } catch (error) {
    return { success: false, error: String(error) };
  }
}

/** 导出为 Claude Desktop 兼容 JSON 配置 */
export async function exportClaudeMcpConfig(): Promise<string | null> {
  if (isDesktopApp()) {
    try {
      const { invoke } = await import("@tauri-apps/api/core");
      return await invoke<string>("export_claude_mcp_config");
    } catch {
      return null;
    }
  }

  try {
    const res = await apiFetch("/api/mcp/export", { method: "GET" });
    if (!res.ok) return null;
    const data = (await res.json()) as { success: boolean; config?: string };
    return data.config ?? null;
  } catch {
    return null;
  }
}

/** 强类型分组桥接视图：收拢审批撤销、MCP 宿主运维与桌面控制安全指令 */
export const approvalBridge = {
  listPersisted: listPersistedApprovals,
  revokePersisted: revokePersistedApproval,
  clearPersisted: clearPersistedApprovals,
} as const;

export const mcpBridge = {
  listServers: listMcpServers,
  listStatuses: listMcpServerStatuses,
  getStatus: getMcpServerStatus,
  saveServer: saveMcpServer,
  deleteServer: deleteMcpServer,
  toggleServer: toggleMcpServer,
  testServer: testMcpServer,
  reconnectServer: reconnectMcpServer,
  refreshTools: refreshMcpServerTools,
  importClaudeConfig: importClaudeMcpConfig,
  exportClaudeConfig: exportClaudeMcpConfig,
} as const;

export const computerControlBridge = {
  getState: getComputerControlState,
  setEnabled: setComputerControlEnabled,
  showOverlay: showControlOverlay,
  hideOverlay: hideControlOverlay,
  getOverlayState: getControlOverlayState,
  onOverlayStateChange: onControlOverlayStateChange,
  onOverlayCursorMove,
  onOverlayCursorAction,
  onEmergencyStop: onEmergencyStopControl,
  emergencyStopHud: controlHudEmergencyStop,
  resumeHud: controlHudResume,
  abortHud: controlHudAbort,
  toggleSessionAuto: toggleComputerControlSessionAuto,
} as const;
