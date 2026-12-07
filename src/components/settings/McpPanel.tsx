import {
  AlertCircle,
  Check,
  ChevronDown,
  ChevronUp,
  Copy,
  Download,
  FileText,
  Globe,
  Loader2,
  Play,
  Plus,
  RefreshCw,
  RotateCcw,
  Server,
  Sparkles,
  Terminal,
  Trash2,
  Upload,
  Wrench,
  X,
} from "lucide-react";
import React, { useCallback, useEffect, useId, useRef, useState } from "react";
import { ConfirmDialog } from "../ConfirmDialog";
import type { Locale } from "../../domain/chat";
import { useLocale } from "../../i18n/locale-context";
import {
  BUILTIN_DESKTOP_CONTROL_ID,
  deleteMcpServer,
  exportClaudeMcpConfig,
  getMcpServerStatus,
  importClaudeMcpConfig,
  listMcpServerStatuses,
  MCP_PRESETS,
  type McpConnectionState,
  type McpPreset,
  type McpServerConfig,
  type McpServerStatus,
  type McpTool,
  type McpTransportType,
  reconnectMcpServer,
  refreshMcpServerTools,
  saveMcpServer,
  testMcpServer,
  toggleMcpServer,
} from "../../services/mcp-manager";

export interface McpPanelProps {
  showToast?: (message: string, tone?: "info" | "error") => void;
}

interface EditModalState {
  open: boolean;
  isNew: boolean;
  id: string;
  name: string;
  description: string;
  enabled: boolean;
  transportType: McpTransportType;
  command: string;
  argsText: string;
  envText: string;
  url: string;
  headersText: string;
}

const INITIAL_EDIT_STATE: EditModalState = {
  open: false,
  isNew: true,
  id: "",
  name: "",
  description: "",
  enabled: true,
  transportType: "stdio",
  command: "",
  argsText: "",
  envText: "",
  url: "",
  headersText: "",
};

const zhCopy = {
  loadFailed: (error: string) => `加载 MCP 服务状态失败: ${error}`,
  enabled: (id: string) => `服务「${id}」已启用`,
  disabled: (id: string) => `服务「${id}」已禁用`,
  toggleFailed: (id: string) => `更新服务「${id}」状态失败`,
  confirmDelete: (name: string) => `确认删除 MCP 服务「${name}」吗？`,
  confirmDeleteAction: "删除",
  deleted: (name: string) => `服务「${name}」已删除`,
  deleteFailed: (id: string) => `删除服务「${id}」失败`,
  reconnected: (name: string, count: number) => `服务「${name}」重连成功！已就绪 ${count} 个工具`,
  reconnectFailed: (name: string, error: string) => `服务「${name}」重连失败: ${error}`,
  refreshedTools: (name: string, count: number) => `已刷新服务「${name}」工具列表（共 ${count} 个）`,
  refreshToolsFailed: (name: string, error: string) => `刷新服务「${name}」工具失败: ${error}`,
  testFailedDefault: "连接测试失败",
  idRequired: "服务 ID 不能为空",
  idInvalid: "服务 ID 仅支持英文字母、数字、下划线与连字符",
  idReserved: "该 ID 由内置电脑控制使用，请在「插件」页开关电脑控制",
  commandRequired: "请输入执行命令（例如 npx, uvx 等）",
  urlRequired: "请输入远程服务端点 URL",
  testPassed: (count: number) => `连接测试成功！发现 ${count} 个工具`,
  testFailed: (error: string) => `连接测试失败: ${error}`,
  unknownError: "未知错误",
  testError: (error: string) => `测试出错: ${error}`,
  saved: (name: string) => `MCP 服务「${name}」已保存`,
  saveFailed: "保存 MCP 服务失败",
  exportFailed: "导出配置失败",
  exported: "已将 Claude Desktop 格式配置复制到剪贴板！",
  clipboardFailed: "复制到剪贴板失败，请允许剪贴板访问权限",
  logsCopied: "已复制诊断日志到剪贴板",
  importEmpty: "请输入要导入的 JSON 内容",
  imported: (count: number) => `导入成功！共导入 ${count} 个服务配置`,
  importFailed: (error: string) => `导入失败: ${error}`,
  invalidFormat: "格式不合法",
  title: "MCP 扩展服务 (Model Context Protocol)",
  description: "基于开放 MCP 标准长驻连接外部工具与数据源。支持持久 stdio 进程池、Streamable HTTP 与长驻 SSE 协议。",
  addServer: "添加 MCP 服务",
  importTitle: "支持导入 Claude Desktop (claude_desktop_config.json) 格式配置",
  importJson: "从 JSON 导入",
  exportTitle: "复制当前配置为 Claude Desktop 格式 JSON",
  exportConfig: "导出配置",
  refreshTitle: "刷新连接状态与工具缓存",
  refresh: "刷新状态",
  configuredBefore: "已配置",
  configuredMiddle: "个服务 · 已连接",
  configuredAfter: "个",
  presetsTitle: "常用 MCP 服务预设模版（一键填入）",
  listTitle: "已配置的 MCP 服务器",
  loading: "正在加载 MCP 服务列表...",
  emptyTitle: "暂未配置任何 MCP 服务",
  emptyDesc: "点击上方「常用 MCP 服务预设模版」快速体验 SQLite 查询或网页抓取，或从 Claude Desktop 配置中导入。",
  addFirst: "添加首个 MCP 服务",
  statusConnected: "已连接",
  statusConnecting: "连接中",
  statusError: "异常",
  statusIdle: "未连接",
  statusDisabled: "已禁用",
  retryBadge: (count: number) => `已自动重试 ${count} 次`,
  reconnect: "重连",
  reconnectAria: (name: string) => `重连 ${name}`,
  refreshTools: "刷新工具",
  refreshToolsAria: (name: string) => `刷新 ${name} 工具列表`,
  logs: "日志",
  logsAria: (name: string) => `查看 ${name} stderr 诊断日志`,
  edit: "编辑",
  editAria: (name: string) => `编辑 ${name}`,
  deleteTitle: "删除服务",
  deleteAria: (name: string) => `删除 ${name}`,
  toggleLabel: (name: string) => `切换服务 ${name} 状态`,
  toolsBefore: "已发现",
  toolsAfter: "个工具能力",
  stderrHeader: (count: number) => `stderr 诊断日志（最近 ${count} / 50 行）`,
  stderrEmpty: "暂无 stderr 输出记录。",
  stderrRefresh: "刷新日志",
  stderrCopy: "复制日志",
  editTitle: "编辑 MCP 服务",
  transportLabel: "传输协议类型",
  transportStdio: "本地命令 (stdio)",
  transportStreamableHttp: "Streamable HTTP",
  transportSse: "长驻 SSE",
  idLabel: "服务 ID（必填，仅限字母数字下划线，作为工具命名空间）",
  idPlaceholder: "例如: sqlite, fetch, my_server",
  nameLabel: "显示名称",
  namePlaceholder: "例如: 本地 SQLite 数据库",
  descLabel: "描述说明（可选）",
  descPlaceholder: "简要描述该服务提供的能力...",
  commandLabel: "执行程序 / 命令 (Command)",
  commandPlaceholder: "例如: uvx, npx, python, node",
  argsLabel: "参数 (Arguments，空格分隔)",
  argsPlaceholder: "例如: mcp-server-sqlite --db-path ./test.db",
  envLabel: "环境变量 (Environment，每行 KEY=VALUE)",
  urlLabel: "服务 URL (Server Endpoint)",
  urlPlaceholderHttp: "例如: http://127.0.0.1:8000/mcp",
  urlPlaceholderSse: "例如: http://127.0.0.1:8000/sse",
  headersLabel: "自定义请求头 (Headers，每行 Key: Value 或 KEY=VALUE，可选)",
  headersPlaceholder: "Authorization: Bearer your-token",
  modalPassed: (count: number) => `测试通过！已成功发现 ${count} 个工具。`,
  modalFailed: (error: string) => `连接失败: ${error}`,
  testConnection: "测试连接",
  cancel: "取消",
  saveServer: "保存服务",
  importModalTitle: "从 JSON 导入 MCP 配置",
  importTextareaLabel: "Claude Desktop JSON 配置内容",
  importHintBefore: "可直接粘贴 Claude Desktop 的",
  importHintMiddle: "（包含",
  importHintAfter: "字段）配置内容：",
  confirmImport: "确认导入",
};

type McpCopy = typeof zhCopy;

const jaCopy: McpCopy = {
  loadFailed: (error) => `MCP サーバー状態の読み込みに失敗しました: ${error}`,
  enabled: (id) => `サーバー「${id}」を有効にしました`,
  disabled: (id) => `サーバー「${id}」を無効にしました`,
  toggleFailed: (id) => `サーバー「${id}」の状態を更新できませんでした`,
  confirmDelete: (name) => `MCP サーバー「${name}」を削除しますか？`,
  confirmDeleteAction: "削除",
  deleted: (name) => `サーバー「${name}」を削除しました`,
  deleteFailed: (id) => `サーバー「${id}」を削除できませんでした`,
  reconnected: (name, count) => `「${name}」に再接続しました（ツール ${count} 件）`,
  reconnectFailed: (name, error) => `「${name}」の再接続に失敗しました: ${error}`,
  refreshedTools: (name, count) => `「${name}」のツール一覧を更新しました（${count} 件）`,
  refreshToolsFailed: (name, error) => `「${name}」のツール更新に失敗しました: ${error}`,
  testFailedDefault: "接続テストに失敗しました",
  idRequired: "サーバー ID を入力してください",
  idInvalid: "サーバー ID には英数字、アンダースコア、ハイフンのみ使用できます",
  idReserved: "この ID は内蔵のパソコン操作で使用しています。「プラグイン」でオン／オフを切り替えてください",
  commandRequired: "実行コマンドを入力してください（例: npx, uvx）",
  urlRequired: "リモートエンドポイント URL を入力してください",
  testPassed: (count) => `接続テストに成功しました。ツールが ${count} 個見つかりました`,
  testFailed: (error) => `接続テストに失敗しました: ${error}`,
  unknownError: "不明なエラー",
  testError: (error) => `テスト中にエラーが発生しました: ${error}`,
  saved: (name) => `MCP サーバー「${name}」を保存しました`,
  saveFailed: "MCP サーバーを保存できませんでした",
  exportFailed: "設定をエクスポートできませんでした",
  exported: "Claude Desktop 形式の設定をクリップボードにコピーしました",
  clipboardFailed: "クリップボードにコピーできませんでした。アクセス権限を確認してください",
  logsCopied: "診断ログをクリップボードにコピーしました",
  importEmpty: "インポートする JSON を入力してください",
  imported: (count) => `インポートしました。サーバー設定 ${count} 件を追加しました`,
  importFailed: (error) => `インポートに失敗しました: ${error}`,
  invalidFormat: "形式が正しくありません",
  title: "MCP 拡張サーバー (Model Context Protocol)",
  description: "オープンな MCP 規格で外部ツールやデータソースへ常駐接続します。永続 stdio プール、Streamable HTTP、常駐 SSE に対応します。",
  addServer: "MCP サーバーを追加",
  importTitle: "Claude Desktop（claude_desktop_config.json）形式の設定をインポートできます",
  importJson: "JSON からインポート",
  exportTitle: "現在の設定を Claude Desktop 形式の JSON としてコピー",
  exportConfig: "設定をエクスポート",
  refreshTitle: "接続状態とツールキャッシュを更新",
  refresh: "状態を更新",
  configuredBefore: "設定済み",
  configuredMiddle: "件 · 接続済み",
  configuredAfter: "件",
  presetsTitle: "よく使う MCP サーバーのテンプレート（ワンクリックで入力）",
  listTitle: "設定済みの MCP サーバー",
  loading: "MCP サーバー一覧を読み込み中…",
  emptyTitle: "MCP サーバーはまだ設定されていません",
  emptyDesc: "上の「よく使う MCP サーバーのテンプレート」から SQLite の検索やウェブ取得を試すか、Claude Desktop の設定をインポートしてください。",
  addFirst: "最初の MCP サーバーを追加",
  statusConnected: "接続済み",
  statusConnecting: "接続中",
  statusError: "エラー",
  statusIdle: "未接続",
  statusDisabled: "無効",
  retryBadge: (count) => `自動再試行 ${count} 回`,
  reconnect: "再接続",
  reconnectAria: (name) => `${name} を再接続`,
  refreshTools: "ツール更新",
  refreshToolsAria: (name) => `${name} のツール一覧を更新`,
  logs: "ログ",
  logsAria: (name) => `${name} の stderr 診断ログを表示`,
  edit: "編集",
  editAria: (name) => `${name} を編集`,
  deleteTitle: "サーバーを削除",
  deleteAria: (name) => `${name} を削除`,
  toggleLabel: (name) => `サーバー ${name} の有効状態を切り替え`,
  toolsBefore: "見つかったツール：",
  toolsAfter: "個",
  stderrHeader: (count) => `stderr 診断ログ（最新 ${count} / 50 行）`,
  stderrEmpty: "stderr の出力はまだありません。",
  stderrRefresh: "ログ更新",
  stderrCopy: "ログをコピー",
  editTitle: "MCP サーバーを編集",
  transportLabel: "通信方式",
  transportStdio: "ローカルコマンド (stdio)",
  transportStreamableHttp: "Streamable HTTP",
  transportSse: "常駐 SSE",
  idLabel: "サーバー ID（必須。英数字とアンダースコアのみ。ツールの名前空間になります）",
  idPlaceholder: "例: sqlite, fetch, my_server",
  nameLabel: "表示名",
  namePlaceholder: "例: ローカル SQLite データベース",
  descLabel: "説明（任意）",
  descPlaceholder: "このサーバーが提供する機能を簡単に説明…",
  commandLabel: "実行プログラム / コマンド (Command)",
  commandPlaceholder: "例: uvx, npx, python, node",
  argsLabel: "引数 (Arguments、スペース区切り)",
  argsPlaceholder: "例: mcp-server-sqlite --db-path ./test.db",
  envLabel: "環境変数 (Environment、1 行に KEY=VALUE)",
  urlLabel: "サーバー URL (Server Endpoint)",
  urlPlaceholderHttp: "例: http://127.0.0.1:8000/mcp",
  urlPlaceholderSse: "例: http://127.0.0.1:8000/sse",
  headersLabel: "カスタムヘッダー (Headers、1 行に Key: Value または KEY=VALUE、任意)",
  headersPlaceholder: "Authorization: Bearer your-token",
  modalPassed: (count) => `テストに成功しました。ツールが ${count} 個見つかりました。`,
  modalFailed: (error) => `接続に失敗しました: ${error}`,
  testConnection: "接続テスト",
  cancel: "キャンセル",
  saveServer: "サーバーを保存",
  importModalTitle: "JSON から MCP 設定をインポート",
  importTextareaLabel: "Claude Desktop JSON 設定",
  importHintBefore: "Claude Desktop の",
  importHintMiddle: "（",
  importHintAfter: "フィールドを含む）の内容をそのまま貼り付けられます：",
  confirmImport: "インポート",
};

const MCP_COPY: Readonly<Record<Locale, McpCopy>> = { "zh-CN": zhCopy, "ja-JP": jaCopy };

/** 内置电脑控制在「插件」页启停，MCP 面板只管理用户自行添加的服务 */
function isUserServer(server: McpServerConfig): boolean {
  return server.id !== BUILTIN_DESKTOP_CONTROL_ID;
}

function formatHeadersText(headers?: Record<string, string>): string {
  return Object.entries(headers ?? {})
    .map(([k, v]) => `${k}: ${v}`)
    .join("\n");
}

function parseHeadersText(text: string): Record<string, string> {
  const headers: Record<string, string> = {};
  for (const rawLine of text.split("\n")) {
    const trimmed = rawLine.trim();
    if (!trimmed || trimmed.startsWith("#")) continue;
    const colonIdx = trimmed.indexOf(":");
    const eqIdx = trimmed.indexOf("=");
    const sepIdx =
      colonIdx > 0 && (eqIdx < 0 || colonIdx < eqIdx) ? colonIdx : eqIdx;
    if (sepIdx > 0) {
      const key = trimmed.slice(0, sepIdx).trim();
      const value = trimmed.slice(sepIdx + 1).trim();
      if (key) headers[key] = value;
    }
  }
  return headers;
}

function transportBadgeText(type: McpTransportType): string {
  if (type === "streamable_http") return "STREAMABLE HTTP";
  return type.toUpperCase();
}

function statusBadgeInfo(
  state: McpConnectionState,
  lastError: string | null | undefined,
  labels: McpCopy,
): { className: string; text: string } {
  switch (state) {
    case "connected":
      return { className: "mcp-status-badge mcp-status-badge--connected", text: labels.statusConnected };
    case "connecting":
      return { className: "mcp-status-badge mcp-status-badge--connecting", text: labels.statusConnecting };
    case "disabled":
      return { className: "mcp-status-badge mcp-status-badge--disabled", text: labels.statusDisabled };
    case "error":
      return lastError
        ? { className: "mcp-status-badge mcp-status-badge--error", text: labels.statusError }
        : { className: "mcp-status-badge mcp-status-badge--idle", text: labels.statusIdle };
  }
}

export const McpPanel: React.FC<McpPanelProps> = ({ showToast }) => {
  const locale = useLocale();
  const labels = MCP_COPY[locale];
  const formIdPrefix = useId();
  const [statuses, setStatuses] = useState<McpServerStatus[]>([]);
  const [pendingDelete, setPendingDelete] = useState<{ id: string; name: string }>();
  const [loading, setLoading] = useState<boolean>(true);
  const [busyAction, setBusyAction] = useState<{ id: string; kind: "reconnect" | "refresh" } | null>(null);
  const [expandedToolsId, setExpandedToolsId] = useState<string | null>(null);
  const [expandedLogsId, setExpandedLogsId] = useState<string | null>(null);

  // 模态弹窗状态
  const [editModal, setEditModal] = useState<EditModalState>(INITIAL_EDIT_STATE);
  const [importModalOpen, setImportModalOpen] = useState<boolean>(false);
  const [importJsonText, setImportJsonText] = useState<string>("");
  const [isImporting, setIsImporting] = useState<boolean>(false);
  const [modalTesting, setModalTesting] = useState<boolean>(false);
  const [modalTestResult, setModalTestResult] = useState<{
    success: boolean;
    tools?: McpTool[];
    error?: string;
  } | null>(null);

  const mountedRef = useRef(true);
  useEffect(() => {
    mountedRef.current = true;
    return () => {
      mountedRef.current = false;
    };
  }, []);

  const notify = useCallback(
    (msg: string, tone: "info" | "error" = "info") => {
      if (showToast) {
        showToast(msg, tone);
      } else {
        console.log(`[Toast ${tone}]: ${msg}`);
      }
    },
    [showToast],
  );

  const reloadStatuses = useCallback(
    async (withSpinner = true) => {
      if (withSpinner) setLoading(true);
      try {
        const list = await listMcpServerStatuses();
        if (!mountedRef.current) return;
        setStatuses(list.filter((st) => isUserServer(st.config)));
      } catch (e) {
        if (!mountedRef.current) return;
        notify(labels.loadFailed(String(e)), "error");
      } finally {
        if (withSpinner && mountedRef.current) {
          setLoading(false);
        }
      }
    },
    [labels, notify],
  );

  useEffect(() => {
    let cancelled = false;
    void listMcpServerStatuses()
      .then((list) => {
        if (cancelled) return;
        setStatuses(list.filter((st) => isUserServer(st.config)));
      })
      .catch((e) => {
        if (cancelled) return;
        notify(labels.loadFailed(String(e)), "error");
      })
      .finally(() => {
        if (!cancelled) {
          setLoading(false);
        }
      });
    return () => {
      cancelled = true;
    };
  }, [labels, notify]);

  // 存在处于连接中状态的启停服务时，短周期轮询直至过渡到稳定态
  const hasConnecting = statuses.some((st) => st.config.enabled && st.state === "connecting");
  useEffect(() => {
    if (!hasConnecting) return;
    const timer = window.setInterval(() => {
      void reloadStatuses(false);
    }, 1500);
    return () => window.clearInterval(timer);
  }, [hasConnecting, reloadStatuses]);

  // 子模态弹窗打开时优先拦截 Esc，避免连带关闭外层设置弹窗
  useEffect(() => {
    if (!editModal.open && !importModalOpen) return;
    const handleCaptureKeyDown = (e: KeyboardEvent) => {
      if (e.key !== "Escape") return;
      e.preventDefault();
      e.stopPropagation();
      if (editModal.open) {
        setEditModal(INITIAL_EDIT_STATE);
      } else if (importModalOpen) {
        setImportModalOpen(false);
      }
    };
    window.addEventListener("keydown", handleCaptureKeyDown, { capture: true });
    return () => window.removeEventListener("keydown", handleCaptureKeyDown, { capture: true });
  }, [editModal.open, importModalOpen]);

  const replaceServerStatus = (nextStatus: McpServerStatus) => {
    setStatuses((prev) =>
      prev.map((item) => (item.config.id === nextStatus.config.id ? nextStatus : item)),
    );
  };

  const handleToggle = async (id: string, currentEnabled: boolean) => {
    const nextEnabled = !currentEnabled;
    const ok = await toggleMcpServer(id, nextEnabled);
    if (ok) {
      setStatuses((prev) =>
        prev.map((st) =>
          st.config.id === id
            ? {
                ...st,
                state: nextEnabled ? "connecting" : "disabled",
                is_online: false,
                last_error: nextEnabled ? st.last_error : null,
                config: { ...st.config, enabled: nextEnabled },
              }
            : st,
        ),
      );
      notify(nextEnabled ? labels.enabled(id) : labels.disabled(id), "info");
      void reloadStatuses(false);
    } else {
      notify(labels.toggleFailed(id), "error");
    }
  };

  const handleDelete = (id: string, name: string) => setPendingDelete({ id, name });

  const confirmDelete = async (id: string, name: string) => {
    setPendingDelete(undefined);
    const ok = await deleteMcpServer(id);
    if (ok) {
      setStatuses((prev) => prev.filter((st) => st.config.id !== id));
      notify(labels.deleted(name || id), "info");
    } else {
      notify(labels.deleteFailed(id), "error");
    }
  };

  const handleReconnect = async (config: McpServerConfig) => {
    setBusyAction({ id: config.id, kind: "reconnect" });
    try {
      const res = await reconnectMcpServer(config.id);
      if (res.status) {
        replaceServerStatus(res.status);
      } else {
        void reloadStatuses(false);
      }
      if (res.success && res.status) {
        if (res.status.tools.length > 0) {
          setExpandedToolsId(config.id);
        }
        notify(labels.reconnected(config.name, res.status.tools.length), "info");
      } else {
        const errMsg = res.error || res.status?.last_error || labels.testFailedDefault;
        notify(labels.reconnectFailed(config.name, errMsg), "error");
      }
    } catch (e) {
      notify(labels.reconnectFailed(config.name, String(e)), "error");
    } finally {
      if (mountedRef.current) setBusyAction(null);
    }
  };

  const handleRefreshTools = async (config: McpServerConfig) => {
    setBusyAction({ id: config.id, kind: "refresh" });
    try {
      const res = await refreshMcpServerTools(config.id);
      if (res.status) {
        replaceServerStatus(res.status);
      } else {
        void reloadStatuses(false);
      }
      if (res.success && res.status) {
        if (res.status.tools.length > 0) {
          setExpandedToolsId(config.id);
        }
        notify(labels.refreshedTools(config.name, res.status.tools.length), "info");
      } else {
        const errMsg = res.error || res.status?.last_error || labels.testFailedDefault;
        notify(labels.refreshToolsFailed(config.name, errMsg), "error");
      }
    } catch (e) {
      notify(labels.refreshToolsFailed(config.name, String(e)), "error");
    } finally {
      if (mountedRef.current) setBusyAction(null);
    }
  };

  const handleRefreshLogs = async (id: string) => {
    const fresh = await getMcpServerStatus(id);
    if (fresh && mountedRef.current) {
      replaceServerStatus(fresh);
    }
  };

  const handleCopyLogs = async (logs: string[]) => {
    try {
      await navigator.clipboard.writeText(logs.join("\n"));
      notify(labels.logsCopied, "info");
    } catch {
      notify(labels.clipboardFailed, "error");
    }
  };

  const handleOpenAddModal = () => {
    setModalTestResult(null);
    setEditModal({
      ...INITIAL_EDIT_STATE,
      open: true,
      isNew: true,
    });
  };

  const handleOpenEditModal = (s: McpServerConfig) => {
    setModalTestResult(null);
    let command = "";
    let argsText = "";
    let envText = "";
    let url = "";
    let headersText = "";

    if (s.transport.type === "stdio") {
      command = s.transport.command;
      argsText = s.transport.args.join(" ");
      envText = Object.entries(s.transport.env ?? {})
        .map(([k, v]) => `${k}=${v}`)
        .join("\n");
    } else {
      url = s.transport.url;
      headersText = formatHeadersText(s.transport.headers);
    }

    setEditModal({
      open: true,
      isNew: false,
      id: s.id,
      name: s.name,
      description: s.description ?? "",
      enabled: s.enabled,
      transportType: s.transport.type,
      command,
      argsText,
      envText,
      url,
      headersText,
    });
  };

  const handleApplyPreset = (preset: McpPreset) => {
    setModalTestResult(null);
    let command = "";
    let argsText = "";
    let envText = "";
    let url = "";
    let headersText = "";

    if (preset.config.transport.type === "stdio") {
      command = preset.config.transport.command;
      argsText = preset.config.transport.args.join(" ");
      envText = Object.entries(preset.config.transport.env ?? {})
        .map(([k, v]) => `${k}=${v}`)
        .join("\n");
    } else {
      url = preset.config.transport.url;
      headersText = formatHeadersText(preset.config.transport.headers);
    }

    setEditModal({
      open: true,
      isNew: true,
      id: preset.config.id,
      name: preset.config.name,
      description: preset.config.description ?? "",
      enabled: true,
      transportType: preset.config.transport.type,
      command,
      argsText,
      envText,
      url,
      headersText,
    });
  };

  const buildConfigFromModal = (): McpServerConfig | null => {
    const trimmedId = editModal.id.trim();
    if (!trimmedId) {
      notify(labels.idRequired, "error");
      return null;
    }
    if (!/^[a-zA-Z0-9_-]+$/.test(trimmedId)) {
      notify(labels.idInvalid, "error");
      return null;
    }
    if (trimmedId === BUILTIN_DESKTOP_CONTROL_ID) {
      notify(labels.idReserved, "error");
      return null;
    }

    const trimmedName = editModal.name.trim() || trimmedId;

    if (editModal.transportType === "stdio") {
      const trimmedCommand = editModal.command.trim();
      if (!trimmedCommand) {
        notify(labels.commandRequired, "error");
        return null;
      }
      const args = editModal.argsText
        .split(/\s+/)
        .map((a) => a.trim())
        .filter(Boolean);

      const env: Record<string, string> = {};
      for (const line of editModal.envText.split("\n")) {
        const trimmed = line.trim();
        if (!trimmed || trimmed.startsWith("#")) continue;
        const eqIdx = trimmed.indexOf("=");
        if (eqIdx > 0) {
          const k = trimmed.slice(0, eqIdx).trim();
          const v = trimmed.slice(eqIdx + 1).trim();
          if (k) env[k] = v;
        }
      }

      return {
        id: trimmedId,
        name: trimmedName,
        description: editModal.description.trim() || undefined,
        enabled: editModal.enabled,
        transport: {
          type: "stdio",
          command: trimmedCommand,
          args,
          env,
        },
      };
    }

    const trimmedUrl = editModal.url.trim();
    if (!trimmedUrl) {
      notify(labels.urlRequired, "error");
      return null;
    }
    const headers = parseHeadersText(editModal.headersText);

    return {
      id: trimmedId,
      name: trimmedName,
      description: editModal.description.trim() || undefined,
      enabled: editModal.enabled,
      transport:
        editModal.transportType === "streamable_http"
          ? {
              type: "streamable_http",
              url: trimmedUrl,
              headers,
            }
          : {
              type: "sse",
              url: trimmedUrl,
              headers,
            },
    };
  };

  const handleModalTest = async () => {
    const cfg = buildConfigFromModal();
    if (!cfg) return;

    setModalTesting(true);
    setModalTestResult(null);
    try {
      const res = await testMcpServer(cfg);
      setModalTestResult(res);
      if (res.success && res.tools) {
        notify(labels.testPassed(res.tools.length), "info");
      } else {
        notify(labels.testFailed(res.error ?? labels.unknownError), "error");
      }
    } catch (e) {
      setModalTestResult({ success: false, error: String(e) });
      notify(labels.testError(String(e)), "error");
    } finally {
      if (mountedRef.current) setModalTesting(false);
    }
  };

  const handleSaveModal = async () => {
    const cfg = buildConfigFromModal();
    if (!cfg) return;

    const ok = await saveMcpServer(cfg);
    if (ok) {
      notify(labels.saved(cfg.name), "info");
      setEditModal(INITIAL_EDIT_STATE);
      void reloadStatuses(false);
    } else {
      notify(labels.saveFailed, "error");
    }
  };

  const handleExportConfig = async () => {
    const jsonStr = await exportClaudeMcpConfig();
    if (!jsonStr) {
      notify(labels.exportFailed, "error");
      return;
    }
    try {
      await navigator.clipboard.writeText(jsonStr);
      notify(labels.exported, "info");
    } catch {
      notify(labels.clipboardFailed, "error");
    }
  };

  const handleImportConfig = async () => {
    const text = importJsonText.trim();
    if (!text) {
      notify(labels.importEmpty, "error");
      return;
    }
    setIsImporting(true);
    try {
      const res = await importClaudeMcpConfig(text);
      if (res.success) {
        notify(labels.imported(res.count ?? 0), "info");
        setImportModalOpen(false);
        setImportJsonText("");
        void reloadStatuses(false);
      } else {
        notify(labels.importFailed(res.error ?? labels.invalidFormat), "error");
      }
    } catch (e) {
      notify(labels.importFailed(String(e)), "error");
    } finally {
      if (mountedRef.current) setIsImporting(false);
    }
  };

  const connectedCount = statuses.filter((st) => st.state === "connected").length;

  return (
    <div className="settings-panel-view settings-panel-view--mcp">
      {/* 顶部标题与说明 */}
      <div className="settings-panel-view__header">
        <h3 className="settings-panel-view__title">{labels.title}</h3>
        <p className="settings-panel-view__desc">{labels.description}</p>
      </div>

      {/* 顶部操作工具栏 */}
      <div className="settings-card-group" style={{ marginBottom: "16px" }}>
        <div
          style={{
            display: "flex",
            alignItems: "center",
            justifyContent: "space-between",
            flexWrap: "wrap",
            gap: "10px",
          }}
        >
          <div style={{ display: "flex", alignItems: "center", gap: "8px", flexWrap: "wrap" }}>
            <button
              type="button"
              className="settings-btn settings-btn--primary"
              onClick={handleOpenAddModal}
              style={{ display: "inline-flex", alignItems: "center", gap: "6px" }}
            >
              <Plus size={14} />
              <span>{labels.addServer}</span>
            </button>

            <button
              type="button"
              className="settings-btn"
              onClick={() => setImportModalOpen(true)}
              style={{ display: "inline-flex", alignItems: "center", gap: "6px" }}
              title={labels.importTitle}
            >
              <Upload size={14} />
              <span>{labels.importJson}</span>
            </button>

            <button
              type="button"
              className="settings-btn"
              onClick={handleExportConfig}
              style={{ display: "inline-flex", alignItems: "center", gap: "6px" }}
              title={labels.exportTitle}
            >
              <Download size={14} />
              <span>{labels.exportConfig}</span>
            </button>

            <button
              type="button"
              className="settings-btn"
              onClick={() => void reloadStatuses(true)}
              disabled={loading}
              style={{ display: "inline-flex", alignItems: "center", gap: "6px" }}
              title={labels.refreshTitle}
            >
              <RefreshCw size={14} className={loading ? "spin-animate" : ""} />
              <span>{labels.refresh}</span>
            </button>
          </div>

          <div style={{ fontSize: "12px", color: "var(--dsw-alias-label-secondary)" }}>
            {labels.configuredBefore} <strong>{statuses.length}</strong> {labels.configuredMiddle}{" "}
            <strong style={{ color: connectedCount > 0 ? "#10b981" : "var(--dsw-alias-label-secondary)" }}>
              {connectedCount}
            </strong>{" "}
            {labels.configuredAfter}
          </div>
        </div>
      </div>

      {/* 快捷模版预设区 */}
      <div className="settings-card-group" style={{ marginBottom: "16px" }}>
        <h4 className="settings-card-group__title" style={{ display: "flex", alignItems: "center", gap: "6px" }}>
          <Sparkles size={14} style={{ color: "var(--accent-brand, #3b82f6)" }} />
          <span>{labels.presetsTitle}</span>
        </h4>
        <div
          style={{
            display: "grid",
            gridTemplateColumns: "repeat(auto-fill, minmax(220px, 1fr))",
            gap: "8px",
            marginTop: "6px",
          }}
        >
          {MCP_PRESETS.map((preset) => (
            <button
              key={preset.id}
              type="button"
              className="settings-btn"
              onClick={() => handleApplyPreset(preset)}
              style={{
                display: "flex",
                flexDirection: "column",
                alignItems: "flex-start",
                padding: "10px 12px",
                height: "auto",
                textAlign: "left",
                background: "var(--dsw-alias-bg-layer-2)",
                border: "1px solid var(--dsw-alias-border-l1)",
                borderRadius: "8px",
                cursor: "pointer",
              }}
            >
              <div style={{ display: "flex", alignItems: "center", gap: "6px", width: "100%" }}>
                <span style={{ fontWeight: 600, fontSize: "12.5px", color: "var(--dsw-alias-label-primary)" }}>
                  {locale === "ja-JP" ? preset.ja.name : preset.name}
                </span>
                <span
                  style={{
                    marginLeft: "auto",
                    fontSize: "10px",
                    padding: "1px 5px",
                    borderRadius: "4px",
                    background: "rgba(59, 130, 246, 0.15)",
                    color: "var(--accent-brand, #3b82f6)",
                  }}
                >
                  {transportBadgeText(preset.config.transport.type)}
                </span>
              </div>
              <div
                style={{
                  fontSize: "11px",
                  color: "var(--dsw-alias-label-secondary)",
                  marginTop: "4px",
                  lineHeight: "1.3",
                }}
              >
                {locale === "ja-JP" ? preset.ja.description : preset.description}
              </div>
            </button>
          ))}
        </div>
      </div>

      {/* 服务列表 */}
      <div className="settings-card-group">
        <h4 className="settings-card-group__title">{labels.listTitle}</h4>

        {loading ? (
          <div
            style={{
              padding: "30px",
              textAlign: "center",
              color: "var(--dsw-alias-label-secondary)",
              fontSize: "13px",
            }}
          >
            <Loader2 size={18} className="spin-animate" style={{ margin: "0 auto 8px" }} />
            {labels.loading}
          </div>
        ) : statuses.length === 0 ? (
          <div
            style={{
              padding: "36px 20px",
              textAlign: "center",
              background: "var(--dsw-alias-bg-layer-2)",
              borderRadius: "10px",
              border: "1px dashed var(--dsw-alias-border-l1)",
            }}
          >
            <Server size={32} style={{ margin: "0 auto 10px", opacity: 0.4 }} />
            <div style={{ fontSize: "13.5px", fontWeight: 600, color: "var(--dsw-alias-label-primary)" }}>
              {labels.emptyTitle}
            </div>
            <div
              style={{
                fontSize: "12px",
                color: "var(--dsw-alias-label-secondary)",
                marginTop: "4px",
                maxWidth: "380px",
                margin: "4px auto 14px",
              }}
            >
              {labels.emptyDesc}
            </div>
            <button
              type="button"
              className="settings-btn settings-btn--primary"
              onClick={handleOpenAddModal}
            >
              <Plus size={14} />
              <span>{labels.addFirst}</span>
            </button>
          </div>
        ) : (
          <div style={{ display: "flex", flexDirection: "column", gap: "10px", marginTop: "6px" }}>
            {statuses.map((st) => {
              const s = st.config;
              const isReconnecting = busyAction?.id === s.id && busyAction.kind === "reconnect";
              const isRefreshing = busyAction?.id === s.id && busyAction.kind === "refresh";
              const isBusy = busyAction?.id === s.id;
              const tools = st.tools ?? [];
              const stderrLogs = st.stderr_logs ?? [];
              const showLogsButton = s.transport.type === "stdio" || stderrLogs.length > 0;
              const isToolsExpanded = expandedToolsId === s.id;
              const isLogsExpanded = expandedLogsId === s.id;
              const badge = statusBadgeInfo(st.state, st.last_error, labels);

              return (
                <div
                  key={s.id}
                  style={{
                    borderRadius: "10px",
                    background: "var(--dsw-alias-bg-layer-2)",
                    border: "1px solid var(--dsw-alias-border-l1)",
                    overflow: "hidden",
                  }}
                >
                  <div
                    style={{
                      display: "flex",
                      alignItems: "center",
                      justifyContent: "space-between",
                      padding: "12px 16px",
                      gap: "12px",
                      flexWrap: "wrap",
                    }}
                  >
                    {/* 左侧信息与状态灯 */}
                    <div style={{ display: "flex", alignItems: "flex-start", gap: "10px", flex: 1, minWidth: "220px" }}>
                      <div style={{ display: "flex", flexDirection: "column", gap: "3px", minWidth: 0, flex: 1 }}>
                        <div style={{ display: "flex", alignItems: "center", gap: "8px", flexWrap: "wrap" }}>
                          <strong
                            style={{
                              fontSize: "13.5px",
                              fontWeight: 600,
                              color: "var(--dsw-alias-label-primary)",
                            }}
                          >
                            {s.name}
                          </strong>
                          <span className={badge.className}>
                            <span className="mcp-status-dot" aria-hidden="true" />
                            <span>{badge.text}</span>
                          </span>
                          <span
                            style={{
                              fontSize: "11px",
                              fontFamily: "var(--font-mono, monospace)",
                              color: "var(--dsw-alias-label-tertiary)",
                            }}
                          >
                            ID: {s.id}
                          </span>
                          <span
                            style={{
                              fontSize: "10px",
                              padding: "1px 6px",
                              borderRadius: "4px",
                              fontWeight: 500,
                              background:
                                s.transport.type === "stdio"
                                  ? "rgba(139, 92, 246, 0.15)"
                                  : s.transport.type === "streamable_http"
                                    ? "rgba(59, 130, 246, 0.15)"
                                    : "rgba(16, 185, 129, 0.15)",
                              color:
                                s.transport.type === "stdio"
                                  ? "#8b5cf6"
                                  : s.transport.type === "streamable_http"
                                    ? "#3b82f6"
                                    : "#10b981",
                            }}
                          >
                            {transportBadgeText(s.transport.type)}
                          </span>
                          {st.reconnect_attempts > 0 && st.state !== "connected" && (
                            <span style={{ fontSize: "10.5px", color: "var(--dsw-alias-label-tertiary)" }}>
                              {labels.retryBadge(st.reconnect_attempts)}
                            </span>
                          )}
                        </div>

                        {s.description && (
                          <div
                            style={{
                              fontSize: "12px",
                              color: "var(--dsw-alias-label-secondary)",
                              lineHeight: "1.4",
                            }}
                          >
                            {s.description}
                          </div>
                        )}

                        <div
                          style={{
                            fontSize: "11px",
                            fontFamily: "var(--font-mono, monospace)",
                            color: "var(--dsw-alias-label-tertiary)",
                            overflow: "hidden",
                            textOverflow: "ellipsis",
                            whiteSpace: "nowrap",
                            marginTop: "2px",
                          }}
                        >
                          {s.transport.type === "stdio"
                            ? `${s.transport.command} ${s.transport.args.join(" ")}`
                            : s.transport.url}
                        </div>

                        {s.enabled && st.last_error && (
                          <div
                            role="alert"
                            style={{
                              fontSize: "11px",
                              color: "#ef4444",
                              marginTop: "4px",
                              display: "flex",
                              alignItems: "flex-start",
                              gap: "4px",
                            }}
                          >
                            <AlertCircle size={12} style={{ marginTop: "2px", flexShrink: 0 }} />
                            <span>{st.last_error}</span>
                          </div>
                        )}
                      </div>
                    </div>

                    {/* 右侧操作按钮 */}
                    <div style={{ display: "flex", alignItems: "center", gap: "6px", flexShrink: 0, flexWrap: "wrap" }}>
                      <button
                        type="button"
                        className="settings-btn"
                        aria-label={labels.reconnectAria(s.name)}
                        onClick={() => void handleReconnect(s)}
                        disabled={!s.enabled || isBusy}
                        style={{ display: "inline-flex", alignItems: "center", gap: "4px", padding: "4px 8px" }}
                      >
                        {isReconnecting ? (
                          <Loader2 size={13} className="spin-animate" />
                        ) : (
                          <RotateCcw size={13} />
                        )}
                        <span style={{ fontSize: "11.5px" }}>{labels.reconnect}</span>
                      </button>

                      <button
                        type="button"
                        className="settings-btn"
                        aria-label={labels.refreshToolsAria(s.name)}
                        onClick={() => void handleRefreshTools(s)}
                        disabled={!s.enabled || isBusy}
                        style={{ display: "inline-flex", alignItems: "center", gap: "4px", padding: "4px 8px" }}
                      >
                        {isRefreshing ? (
                          <Loader2 size={13} className="spin-animate" />
                        ) : (
                          <RefreshCw size={13} />
                        )}
                        <span style={{ fontSize: "11.5px" }}>{labels.refreshTools}</span>
                      </button>

                      {showLogsButton && (
                        <button
                          type="button"
                          className="settings-btn"
                          aria-label={labels.logsAria(s.name)}
                          aria-expanded={isLogsExpanded}
                          onClick={() => setExpandedLogsId(isLogsExpanded ? null : s.id)}
                          style={{ display: "inline-flex", alignItems: "center", gap: "4px", padding: "4px 8px" }}
                        >
                          <FileText size={13} />
                          <span style={{ fontSize: "11.5px" }}>
                            {labels.logs}
                            {stderrLogs.length > 0 ? ` (${stderrLogs.length})` : ""}
                          </span>
                        </button>
                      )}

                      <button
                        type="button"
                        className="settings-btn"
                        aria-label={labels.editAria(s.name)}
                        onClick={() => handleOpenEditModal(s)}
                        style={{ padding: "4px 8px", fontSize: "11.5px" }}
                      >
                        {labels.edit}
                      </button>

                      <button
                        type="button"
                        className="settings-btn"
                        aria-label={labels.deleteAria(s.name)}
                        onClick={() => handleDelete(s.id, s.name)}
                        style={{ padding: "4px 6px", color: "var(--dsw-alias-label-tertiary)" }}
                        title={labels.deleteTitle}
                      >
                        <Trash2 size={13} />
                      </button>

                      {/* 启停开关 */}
                      <button
                        type="button"
                        role="switch"
                        aria-checked={s.enabled}
                        className={`settings-toggle-switch ${s.enabled ? "settings-toggle-switch--active" : ""}`}
                        onClick={() => void handleToggle(s.id, s.enabled)}
                        aria-label={labels.toggleLabel(s.name)}
                      >
                        <span className="settings-toggle-knob" />
                      </button>
                    </div>
                  </div>

                  {/* 工具列表展开入口 */}
                  {tools.length > 0 && (
                    <div
                      style={{
                        borderTop: "1px solid var(--dsw-alias-border-l1)",
                        padding: "6px 16px",
                        background: "rgba(0, 0, 0, 0.03)",
                      }}
                    >
                      <button
                        type="button"
                        aria-expanded={isToolsExpanded}
                        onClick={() => setExpandedToolsId(isToolsExpanded ? null : s.id)}
                        style={{
                          display: "flex",
                          alignItems: "center",
                          gap: "6px",
                          width: "100%",
                          background: "transparent",
                          border: "none",
                          cursor: "pointer",
                          color: "var(--dsw-alias-label-secondary)",
                          fontSize: "11.5px",
                          padding: "2px 0",
                        }}
                      >
                        <Wrench size={12} />
                        <span>{labels.toolsBefore} <strong>{tools.length}</strong> {labels.toolsAfter}</span>
                        {isToolsExpanded ? (
                          <ChevronUp size={13} style={{ marginLeft: "auto" }} />
                        ) : (
                          <ChevronDown size={13} style={{ marginLeft: "auto" }} />
                        )}
                      </button>

                      {isToolsExpanded && (
                        <div style={{ marginTop: "8px", display: "flex", flexDirection: "column", gap: "6px" }}>
                          {tools.map((t) => (
                            <div
                              key={t.name}
                              style={{
                                padding: "6px 10px",
                                borderRadius: "6px",
                                background: "var(--dsw-alias-bg-layer-1)",
                                border: "1px solid var(--dsw-alias-border-l1)",
                                fontSize: "11.5px",
                              }}
                            >
                              <div style={{ display: "flex", alignItems: "center", gap: "6px" }}>
                                <strong style={{ color: "var(--accent-brand, #3b82f6)", fontFamily: "monospace" }}>
                                  mcp__{s.id}__{t.name}
                                </strong>
                              </div>
                              {t.description && (
                                <div style={{ color: "var(--dsw-alias-label-secondary)", marginTop: "2px", fontSize: "11px" }}>
                                  {t.description}
                                </div>
                              )}
                            </div>
                          ))}
                        </div>
                      )}
                    </div>
                  )}

                  {/* stderr 诊断日志面板 */}
                  {isLogsExpanded && (
                    <div className="mcp-stderr-drawer">
                      <div className="mcp-stderr-drawer__header">
                        <span>{labels.stderrHeader(stderrLogs.length)}</span>
                        <div style={{ display: "flex", gap: "6px" }}>
                          <button
                            type="button"
                            className="settings-btn settings-btn--sm"
                            onClick={() => void handleRefreshLogs(s.id)}
                          >
                            <RefreshCw size={11} style={{ marginRight: "4px" }} />
                            <span>{labels.stderrRefresh}</span>
                          </button>
                          {stderrLogs.length > 0 && (
                            <button
                              type="button"
                              className="settings-btn settings-btn--sm"
                              onClick={() => void handleCopyLogs(stderrLogs)}
                            >
                              <Copy size={11} style={{ marginRight: "4px" }} />
                              <span>{labels.stderrCopy}</span>
                            </button>
                          )}
                        </div>
                      </div>
                      <pre className="mcp-stderr-console">
                        {stderrLogs.length > 0 ? stderrLogs.join("\n") : labels.stderrEmpty}
                      </pre>
                    </div>
                  )}
                </div>
              );
            })}
          </div>
        )}
      </div>

      {/* ─── 添加 / 编辑服务模态框 ─────────────────── */}
      {editModal.open && (
        <div
          role="dialog"
          aria-modal="true"
          aria-labelledby={`${formIdPrefix}-edit-title`}
          style={{
            position: "fixed",
            inset: 0,
            background: "rgba(0, 0, 0, 0.5)",
            backdropFilter: "blur(4px)",
            display: "flex",
            alignItems: "center",
            justifyContent: "center",
            zIndex: 1000,
            padding: "20px",
          }}
        >
          <div
            style={{
              width: "100%",
              maxWidth: "540px",
              maxHeight: "90vh",
              overflowY: "auto",
              background: "var(--dsw-alias-bg-base)",
              borderRadius: "12px",
              border: "1px solid var(--dsw-alias-border-l1)",
              padding: "22px",
              boxShadow: "0 10px 30px rgba(0, 0, 0, 0.3)",
              display: "flex",
              flexDirection: "column",
              gap: "14px",
            }}
          >
            <div style={{ display: "flex", alignItems: "center", justifyContent: "space-between" }}>
              <h3
                id={`${formIdPrefix}-edit-title`}
                style={{ margin: 0, fontSize: "15px", fontWeight: 600, color: "var(--dsw-alias-label-primary)" }}
              >
                {editModal.isNew ? labels.addServer : labels.editTitle}
              </h3>
              <button
                type="button"
                className="settings-link-btn"
                aria-label={labels.cancel}
                onClick={() => setEditModal(INITIAL_EDIT_STATE)}
                style={{ padding: "4px" }}
              >
                <X size={16} />
              </button>
            </div>

            {/* 协议类型切换 */}
            <div>
              <div style={{ fontSize: "12px", fontWeight: 600, color: "var(--dsw-alias-label-primary)", display: "block", marginBottom: "6px" }}>
                {labels.transportLabel}
              </div>
              <div style={{ display: "flex", gap: "8px", flexWrap: "wrap" }}>
                <button
                  type="button"
                  className={`settings-btn ${editModal.transportType === "stdio" ? "settings-btn--primary" : ""}`}
                  onClick={() => setEditModal((prev) => ({ ...prev, transportType: "stdio" }))}
                  style={{ flex: 1, minWidth: "130px", padding: "8px" }}
                >
                  <Terminal size={14} style={{ marginRight: "4px", verticalAlign: "middle" }} />
                  {labels.transportStdio}
                </button>
                <button
                  type="button"
                  className={`settings-btn ${editModal.transportType === "streamable_http" ? "settings-btn--primary" : ""}`}
                  onClick={() => setEditModal((prev) => ({ ...prev, transportType: "streamable_http" }))}
                  style={{ flex: 1, minWidth: "130px", padding: "8px" }}
                >
                  <Globe size={14} style={{ marginRight: "4px", verticalAlign: "middle" }} />
                  {labels.transportStreamableHttp}
                </button>
                <button
                  type="button"
                  className={`settings-btn ${editModal.transportType === "sse" ? "settings-btn--primary" : ""}`}
                  onClick={() => setEditModal((prev) => ({ ...prev, transportType: "sse" }))}
                  style={{ flex: 1, minWidth: "110px", padding: "8px" }}
                >
                  <Server size={14} style={{ marginRight: "4px", verticalAlign: "middle" }} />
                  {labels.transportSse}
                </button>
              </div>
            </div>

            {/* 服务唯一 ID */}
            <div>
              <label
                htmlFor={`${formIdPrefix}-id`}
                style={{ fontSize: "12px", fontWeight: 600, color: "var(--dsw-alias-label-primary)", display: "block", marginBottom: "4px" }}
              >
                {labels.idLabel}
              </label>
              <input
                id={`${formIdPrefix}-id`}
                type="text"
                value={editModal.id}
                disabled={!editModal.isNew}
                onChange={(e) => setEditModal((prev) => ({ ...prev, id: e.target.value }))}
                placeholder={labels.idPlaceholder}
                style={{
                  width: "100%",
                  padding: "8px 10px",
                  borderRadius: "6px",
                  border: "1px solid var(--dsw-alias-border-l1)",
                  background: "var(--dsw-alias-bg-layer-2)",
                  color: "var(--dsw-alias-label-primary)",
                  fontSize: "12.5px",
                  boxSizing: "border-box",
                }}
              />
            </div>

            {/* 服务显示名称 */}
            <div>
              <label
                htmlFor={`${formIdPrefix}-name`}
                style={{ fontSize: "12px", fontWeight: 600, color: "var(--dsw-alias-label-primary)", display: "block", marginBottom: "4px" }}
              >
                {labels.nameLabel}
              </label>
              <input
                id={`${formIdPrefix}-name`}
                type="text"
                value={editModal.name}
                onChange={(e) => setEditModal((prev) => ({ ...prev, name: e.target.value }))}
                placeholder={labels.namePlaceholder}
                style={{
                  width: "100%",
                  padding: "8px 10px",
                  borderRadius: "6px",
                  border: "1px solid var(--dsw-alias-border-l1)",
                  background: "var(--dsw-alias-bg-layer-2)",
                  color: "var(--dsw-alias-label-primary)",
                  fontSize: "12.5px",
                  boxSizing: "border-box",
                }}
              />
            </div>

            {/* 描述信息 */}
            <div>
              <label
                htmlFor={`${formIdPrefix}-desc`}
                style={{ fontSize: "12px", fontWeight: 600, color: "var(--dsw-alias-label-primary)", display: "block", marginBottom: "4px" }}
              >
                {labels.descLabel}
              </label>
              <input
                id={`${formIdPrefix}-desc`}
                type="text"
                value={editModal.description}
                onChange={(e) => setEditModal((prev) => ({ ...prev, description: e.target.value }))}
                placeholder={labels.descPlaceholder}
                style={{
                  width: "100%",
                  padding: "8px 10px",
                  borderRadius: "6px",
                  border: "1px solid var(--dsw-alias-border-l1)",
                  background: "var(--dsw-alias-bg-layer-2)",
                  color: "var(--dsw-alias-label-primary)",
                  fontSize: "12.5px",
                  boxSizing: "border-box",
                }}
              />
            </div>

            {/* stdio / 远程传输表单项 */}
            {editModal.transportType === "stdio" ? (
              <>
                <div>
                  <label
                    htmlFor={`${formIdPrefix}-cmd`}
                    style={{ fontSize: "12px", fontWeight: 600, color: "var(--dsw-alias-label-primary)", display: "block", marginBottom: "4px" }}
                  >
                    {labels.commandLabel}
                  </label>
                  <input
                    id={`${formIdPrefix}-cmd`}
                    type="text"
                    value={editModal.command}
                    onChange={(e) => setEditModal((prev) => ({ ...prev, command: e.target.value }))}
                    placeholder={labels.commandPlaceholder}
                    style={{
                      width: "100%",
                      padding: "8px 10px",
                      borderRadius: "6px",
                      border: "1px solid var(--dsw-alias-border-l1)",
                      background: "var(--dsw-alias-bg-layer-2)",
                      color: "var(--dsw-alias-label-primary)",
                      fontSize: "12.5px",
                      fontFamily: "monospace",
                      boxSizing: "border-box",
                    }}
                  />
                </div>

                <div>
                  <label
                    htmlFor={`${formIdPrefix}-args`}
                    style={{ fontSize: "12px", fontWeight: 600, color: "var(--dsw-alias-label-primary)", display: "block", marginBottom: "4px" }}
                  >
                    {labels.argsLabel}
                  </label>
                  <input
                    id={`${formIdPrefix}-args`}
                    type="text"
                    value={editModal.argsText}
                    onChange={(e) => setEditModal((prev) => ({ ...prev, argsText: e.target.value }))}
                    placeholder={labels.argsPlaceholder}
                    style={{
                      width: "100%",
                      padding: "8px 10px",
                      borderRadius: "6px",
                      border: "1px solid var(--dsw-alias-border-l1)",
                      background: "var(--dsw-alias-bg-layer-2)",
                      color: "var(--dsw-alias-label-primary)",
                      fontSize: "12.5px",
                      fontFamily: "monospace",
                      boxSizing: "border-box",
                    }}
                  />
                </div>

                <div>
                  <label
                    htmlFor={`${formIdPrefix}-env`}
                    style={{ fontSize: "12px", fontWeight: 600, color: "var(--dsw-alias-label-primary)", display: "block", marginBottom: "4px" }}
                  >
                    {labels.envLabel}
                  </label>
                  <textarea
                    id={`${formIdPrefix}-env`}
                    rows={2}
                    value={editModal.envText}
                    onChange={(e) => setEditModal((prev) => ({ ...prev, envText: e.target.value }))}
                    placeholder="API_KEY=xxx&#10;PORT=8080"
                    style={{
                      width: "100%",
                      padding: "8px 10px",
                      borderRadius: "6px",
                      border: "1px solid var(--dsw-alias-border-l1)",
                      background: "var(--dsw-alias-bg-layer-2)",
                      color: "var(--dsw-alias-label-primary)",
                      fontSize: "12px",
                      fontFamily: "monospace",
                      boxSizing: "border-box",
                    }}
                  />
                </div>
              </>
            ) : (
              <>
                <div>
                  <label
                    htmlFor={`${formIdPrefix}-url`}
                    style={{ fontSize: "12px", fontWeight: 600, color: "var(--dsw-alias-label-primary)", display: "block", marginBottom: "4px" }}
                  >
                    {labels.urlLabel}
                  </label>
                  <input
                    id={`${formIdPrefix}-url`}
                    type="text"
                    value={editModal.url}
                    onChange={(e) => setEditModal((prev) => ({ ...prev, url: e.target.value }))}
                    placeholder={
                      editModal.transportType === "streamable_http"
                        ? labels.urlPlaceholderHttp
                        : labels.urlPlaceholderSse
                    }
                    style={{
                      width: "100%",
                      padding: "8px 10px",
                      borderRadius: "6px",
                      border: "1px solid var(--dsw-alias-border-l1)",
                      background: "var(--dsw-alias-bg-layer-2)",
                      color: "var(--dsw-alias-label-primary)",
                      fontSize: "12.5px",
                      fontFamily: "monospace",
                      boxSizing: "border-box",
                    }}
                  />
                </div>

                <div>
                  <label
                    htmlFor={`${formIdPrefix}-headers`}
                    style={{ fontSize: "12px", fontWeight: 600, color: "var(--dsw-alias-label-primary)", display: "block", marginBottom: "4px" }}
                  >
                    {labels.headersLabel}
                  </label>
                  <textarea
                    id={`${formIdPrefix}-headers`}
                    rows={2}
                    value={editModal.headersText}
                    onChange={(e) => setEditModal((prev) => ({ ...prev, headersText: e.target.value }))}
                    placeholder={labels.headersPlaceholder}
                    style={{
                      width: "100%",
                      padding: "8px 10px",
                      borderRadius: "6px",
                      border: "1px solid var(--dsw-alias-border-l1)",
                      background: "var(--dsw-alias-bg-layer-2)",
                      color: "var(--dsw-alias-label-primary)",
                      fontSize: "12px",
                      fontFamily: "monospace",
                      boxSizing: "border-box",
                    }}
                  />
                </div>
              </>
            )}

            {/* 测试结果提示 */}
            {modalTestResult && (
              <div
                role={modalTestResult.success ? "status" : "alert"}
                style={{
                  padding: "8px 12px",
                  borderRadius: "6px",
                  fontSize: "12px",
                  background: modalTestResult.success ? "rgba(16, 185, 129, 0.12)" : "rgba(239, 68, 68, 0.12)",
                  color: modalTestResult.success ? "#10b981" : "#ef4444",
                  display: "flex",
                  alignItems: "center",
                  gap: "6px",
                }}
              >
                {modalTestResult.success ? (
                  <>
                    <Check size={14} />
                    <span>{labels.modalPassed(modalTestResult.tools?.length ?? 0)}</span>
                  </>
                ) : (
                  <>
                    <AlertCircle size={14} />
                    <span>{labels.modalFailed(modalTestResult.error ?? labels.unknownError)}</span>
                  </>
                )}
              </div>
            )}

            {/* 底部按钮栏 */}
            <div style={{ display: "flex", alignItems: "center", justifyContent: "space-between", marginTop: "6px" }}>
              <button
                type="button"
                className="settings-btn"
                onClick={() => void handleModalTest()}
                disabled={modalTesting}
                style={{ display: "inline-flex", alignItems: "center", gap: "6px" }}
              >
                {modalTesting ? <Loader2 size={13} className="spin-animate" /> : <Play size={13} />}
                <span>{labels.testConnection}</span>
              </button>

              <div style={{ display: "flex", gap: "8px" }}>
                <button
                  type="button"
                  className="settings-btn"
                  onClick={() => setEditModal(INITIAL_EDIT_STATE)}
                >
                  {labels.cancel}
                </button>
                <button
                  type="button"
                  className="settings-btn settings-btn--primary"
                  onClick={() => void handleSaveModal()}
                >
                  {labels.saveServer}
                </button>
              </div>
            </div>
          </div>
        </div>
      )}

      {/* ─── 从 JSON 导入模态框 ───────────────────── */}
      {importModalOpen && (
        <div
          role="dialog"
          aria-modal="true"
          aria-labelledby={`${formIdPrefix}-import-title`}
          style={{
            position: "fixed",
            inset: 0,
            background: "rgba(0, 0, 0, 0.5)",
            backdropFilter: "blur(4px)",
            display: "flex",
            alignItems: "center",
            justifyContent: "center",
            zIndex: 1000,
            padding: "20px",
          }}
        >
          <div
            style={{
              width: "100%",
              maxWidth: "500px",
              background: "var(--dsw-alias-bg-base)",
              borderRadius: "12px",
              border: "1px solid var(--dsw-alias-border-l1)",
              padding: "22px",
              boxShadow: "0 10px 30px rgba(0, 0, 0, 0.3)",
              display: "flex",
              flexDirection: "column",
              gap: "12px",
            }}
          >
            <div style={{ display: "flex", alignItems: "center", justifyContent: "space-between" }}>
              <h3
                id={`${formIdPrefix}-import-title`}
                style={{ margin: 0, fontSize: "15px", fontWeight: 600, color: "var(--dsw-alias-label-primary)" }}
              >
                {labels.importModalTitle}
              </h3>
              <button
                type="button"
                className="settings-link-btn"
                aria-label={labels.cancel}
                onClick={() => setImportModalOpen(false)}
                style={{ padding: "4px" }}
              >
                <X size={16} />
              </button>
            </div>

            <p style={{ margin: 0, fontSize: "12px", color: "var(--dsw-alias-label-secondary)" }}>
              {labels.importHintBefore} <code>claude_desktop_config.json</code>
              {labels.importHintMiddle}
              <code>mcpServers</code> {labels.importHintAfter}
            </p>

            <label htmlFor={`${formIdPrefix}-import-json`} className="visually-hidden">
              {labels.importTextareaLabel}
            </label>
            <textarea
              id={`${formIdPrefix}-import-json`}
              rows={8}
              value={importJsonText}
              onChange={(e) => setImportJsonText(e.target.value)}
              placeholder={`{\n  "mcpServers": {\n    "sqlite": {\n      "command": "uvx",\n      "args": ["mcp-server-sqlite", "--db-path", "test.db"]\n    }\n  }\n}`}
              style={{
                width: "100%",
                padding: "10px",
                borderRadius: "6px",
                border: "1px solid var(--dsw-alias-border-l1)",
                background: "var(--dsw-alias-bg-layer-2)",
                color: "var(--dsw-alias-label-primary)",
                fontSize: "12px",
                fontFamily: "monospace",
                boxSizing: "border-box",
              }}
            />

            <div style={{ display: "flex", justifyContent: "flex-end", gap: "8px", marginTop: "4px" }}>
              <button
                type="button"
                className="settings-btn"
                onClick={() => setImportModalOpen(false)}
              >
                {labels.cancel}
              </button>
              <button
                type="button"
                className="settings-btn settings-btn--primary"
                onClick={() => void handleImportConfig()}
                disabled={isImporting}
              >
                {isImporting ? <Loader2 size={13} className="spin-animate" /> : <Upload size={13} />}
                <span>{labels.confirmImport}</span>
              </button>
            </div>
          </div>
        </div>
      )}

      <ConfirmDialog
        open={pendingDelete !== undefined}
        title={pendingDelete !== undefined ? labels.confirmDelete(pendingDelete.name || pendingDelete.id) : ""}
        confirmLabel={labels.confirmDeleteAction}
        cancelLabel={labels.cancel}
        danger
        onCancel={() => setPendingDelete(undefined)}
        onConfirm={() => {
          if (pendingDelete !== undefined) void confirmDelete(pendingDelete.id, pendingDelete.name);
        }}
      />
    </div>
  );
};
