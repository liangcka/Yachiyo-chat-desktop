import type { SettingsTabKey } from "../../components/settings/SettingsModal";
import type { ExecutionMode } from "../../components/desktop/ModeSelect";
import type { PaletteCommand } from "../../features/palette/commands";
import { getProjectDisplayName, sameWorkspace } from "../../services/project-manager";

export interface DesktopCommandState {
  ja: boolean;
  /** 桌面版才有项目、编辑器文件与终端 */
  desktop: boolean;
  project: string | null;
  recentProjects: readonly string[];
  running: boolean;
  executionMode: ExecutionMode;
  dark: boolean;
  /** 编辑器正在显示的文件 */
  currentFile?: string;
  activeModel?: string;
  models: readonly { id: string; label: string }[];
  conversations: readonly { id: string; title: string }[];
  activeConversation?: string;
}

export interface DesktopCommandActions {
  newChat(): void;
  selectConversation(id: string): void;
  showView(view: "chat" | "editor"): void;
  toggleSidebar(): void;
  toggleRightPane(): void;
  toggleTerminal(): void;
  newTerminal(): void;
  pickProject(): void;
  openProject(path: string): void;
  openReview(): void;
  openGit(): void;
  reloadFile(): void;
  setExecutionMode(mode: ExecutionMode): void;
  selectModel(id: string): void;
  toggleTheme(): void;
  stop(): void;
  openSettings(tab: SettingsTabKey): void;
  openPalette(query: string): void;
}

const SETTINGS: readonly [SettingsTabKey, string, string, string][] = [
  ["general", "常规", "一般", "general privacy 隐私"],
  ["appearance", "外观", "外観", "appearance theme language 主题 语言 言語 テーマ"],
  ["models", "模型", "モデル", "models api key provider 密钥 供应商"],
  ["custom", "技能与记忆", "スキルと記憶", "skills memory 自定义"],
  ["browser", "联网搜索", "ウェブ検索", "web search 浏览器"],
  ["mcp", "MCP 服务", "MCP サーバー", "mcp server tools 工具"],
  ["plugins", "插件", "プラグイン", "plugins extension 扩展"],
  ["app", "应用与存储", "アプリとストレージ", "app storage data update 数据 更新"],
  ["shortcuts", "快捷键", "ショートカット", "shortcuts keyboard hotkey 键盘"],
];

/** 命令面板里的全部条目。不可用的命令保留并写明原因，浏览器版没有的功能不列出 */
export function desktopCommands(state: DesktopCommandState, actions: DesktopCommandActions): PaletteCommand[] {
  const { ja, desktop } = state;
  const text = (zh: string, jp: string) => (ja ? jp : zh);
  const group = text("命令", "コマンド");
  const inUse = text("正在使用", "使用中");
  const modes: readonly [ExecutionMode, string, string, string][] = [
    ["readonly", "只读", "読み取り", "readonly read only plan 计划"],
    ["confirm", "自动", "自動", "confirm auto approve 审批 確認"],
    ["full_auto", "完全访问", "完全アクセス", "full access yolo 全部权限"],
  ];
  const desktopOnly: PaletteCommand[] = desktop ? [
    { id: "open-file", group, label: text("按名字打开文件", "ファイル名で開く"), keywords: "quick open file go to 查找文件", shortcut: "Ctrl+P", transient: true, run: () => actions.openPalette("") },
    { id: "search-content", group, label: text("搜索项目内容", "プロジェクト内を検索"), keywords: "find in files search grep 全局搜索 全文検索", shortcut: "Ctrl+Shift+F", transient: true, run: () => actions.openPalette("%") },
    { id: "toggle-terminal", group, label: text("打开或收起终端", "ターミナルを開く / 閉じる"), keywords: "toggle terminal shell console 命令行 控制台", shortcut: "Ctrl+`", run: actions.toggleTerminal },
    { id: "new-terminal", group, label: text("新建终端", "ターミナルを作成"), keywords: "new terminal shell console 命令行", run: actions.newTerminal },
    { id: "open-project", group, label: text("打开项目文件夹", "プロジェクトを開く"), keywords: "open folder workspace project 工作区 フォルダ", run: actions.pickProject },
    { id: "open-review", group, label: text("打开代码审阅", "コードレビューを開く"), keywords: "review diff changes 变更 差异 改动", run: actions.openReview },
    { id: "open-git", group, label: text("提交改动", "変更をコミット"), keywords: "git commit branch stage 工作区 分支 暂存 ブランチ", run: actions.openGit },
    {
      id: "reload-file", group, label: text("从磁盘重新加载文件", "ファイルを再読み込み"), keywords: "reload revert file 刷新 还原",
      ...(state.currentFile === undefined ? { unavailable: text("没有打开的文件", "開いているファイルがありません") } : {}),
      run: actions.reloadFile,
    },
    ...modes.map(([mode, zh, jp, keywords]): PaletteCommand => ({
      id: `mode-${mode}`, group, label: text(`执行模式：${zh}`, `実行モード：${jp}`), keywords: `execution mode permission 权限 ${keywords}`,
      ...(state.executionMode === mode ? { unavailable: inUse } : {}),
      run: () => actions.setExecutionMode(mode),
    })),
  ] : [];
  const projects = desktop ? state.recentProjects.map((path): PaletteCommand => ({
    id: `project-${path}`, group: text("项目", "プロジェクト"),
    label: text(`切换到 ${getProjectDisplayName(path, "zh-CN")}`, `${getProjectDisplayName(path, "ja-JP")} に切り替え`), keywords: `switch project ${path}`,
    ...(sameWorkspace(path, state.project) ? { unavailable: text("当前项目", "現在のプロジェクト") } : {}),
    run: () => actions.openProject(path),
  })) : [];
  return [
    { id: "new-chat", group, label: text("新建对话", "新しい会話"), keywords: "new chat conversation 会话", shortcut: "Ctrl+N", run: actions.newChat },
    {
      id: "stop", group, label: text("停止当前任务", "現在のタスクを停止"), keywords: "stop cancel abort 取消 中止",
      ...(state.running ? {} : { unavailable: text("没有正在运行的任务", "実行中のタスクはありません") }),
      run: actions.stop,
    },
    { id: "view-chat", group, label: text("切换到对话", "会話を表示"), keywords: "show chat view 视图", shortcut: "Ctrl+1", run: () => actions.showView("chat") },
    { id: "view-editor", group, label: text("切换到编辑器", "エディターを表示"), keywords: "show editor view code 代码 视图", shortcut: "Ctrl+2", run: () => actions.showView("editor") },
    ...desktopOnly,
    { id: "toggle-sidebar", group, label: text("折叠或展开侧边栏", "サイドバーを折りたたむ / 展開"), keywords: "toggle sidebar history 历史", shortcut: "Ctrl+[", run: actions.toggleSidebar },
    { id: "toggle-right-pane", group, label: text("打开或收起成果面板", "成果パネルを開く / 閉じる"), keywords: "toggle artifacts panel 右侧", shortcut: "Ctrl+B", run: actions.toggleRightPane },
    { id: "toggle-theme", group, label: state.dark ? text("切换到浅色主题", "ライトテーマに切り替え") : text("切换到深色主题", "ダークテーマに切り替え"), keywords: "theme dark light mode 夜间 外观", run: actions.toggleTheme },
    ...projects,
    ...SETTINGS.map(([tab, zh, jp, keywords]): PaletteCommand => ({
      id: `settings-${tab}`, group: text("设置", "設定"), label: text(zh, jp), keywords: `settings preferences ${keywords}`,
      ...(tab === "general" ? { shortcut: "Ctrl+," } : {}),
      run: () => actions.openSettings(tab),
    })),
    ...state.models.map((model): PaletteCommand => ({
      id: `model-${model.id}`, group: text("模型", "モデル"), label: model.label, keywords: "switch model 切换模型",
      ...(model.id === state.activeModel ? { unavailable: inUse } : {}),
      run: () => actions.selectModel(model.id),
    })),
    ...state.conversations.map((conversation): PaletteCommand => ({
      id: `chat-${conversation.id}`, group: text("对话", "会話"), label: conversation.title, transient: true,
      ...(conversation.id === state.activeConversation ? { unavailable: text("当前对话", "現在の会話") } : {}),
      run: () => actions.selectConversation(conversation.id),
    })),
  ];
}
