import type { McpServerConfig } from "./desktop-bridge";

export {
  BUILTIN_DESKTOP_CONTROL_ID,
  deleteMcpServer,
  exportClaudeMcpConfig,
  getMcpServerStatus,
  importClaudeMcpConfig,
  listMcpServers,
  listMcpServerStatuses,
  mcpBridge,
  reconnectMcpServer,
  refreshMcpServerTools,
  saveMcpServer,
  testMcpServer,
  toggleMcpServer,
  type McpActionResult,
  type McpConnectionState,
  type McpServerConfig,
  type McpServerStatus,
  type McpTool,
  type McpTransportConfig,
  type McpTransportSse,
  type McpTransportStdio,
  type McpTransportStreamableHttp,
  type McpTransportType,
} from "./desktop-bridge";

/** 常用内置 MCP 模版预设 */
export interface McpPreset {
  id: string;
  name: string;
  description: string;
  /** 日文界面展示用的名称与说明；填入表单的 config 仍为用户可编辑的数据 */
  ja: { name: string; description: string };
  category: "database" | "filesystem" | "developer" | "web" | "general";
  config: McpServerConfig;
}

export const MCP_PRESETS: McpPreset[] = [
  {
    id: "sqlite",
    name: "SQLite 数据库",
    description: "通过只读/写入能力查询与分析本地 SQLite 数据库文件",
    ja: { name: "SQLite データベース", description: "ローカルの SQLite データベースファイルを読み書きして検索・分析します" },
    category: "database",
    config: {
      id: "sqlite",
      name: "SQLite 数据库",
      description: "本地 SQLite 数据库访问与查询",
      enabled: true,
      transport: {
        type: "stdio",
        command: "uvx",
        args: ["mcp-server-sqlite", "--db-path", "./app.db"],
        env: {},
      },
    },
  },
  {
    id: "fetch",
    name: "Web Fetch 网页内容抓取",
    description: "抓取并转换指定网页为 Markdown 格式，提取页面信息",
    ja: { name: "Web Fetch ウェブページ取得", description: "指定したウェブページを取得して Markdown に変換し、情報を抽出します" },
    category: "web",
    config: {
      id: "fetch",
      name: "网页内容抓取",
      description: "转换网络 HTML 网页为 Markdown 并提取核心内容",
      enabled: true,
      transport: {
        type: "stdio",
        command: "uvx",
        args: ["mcp-server-fetch"],
        env: {},
      },
    },
  },
  {
    id: "filesystem",
    name: "文件系统扩展 (Filesystem)",
    description: "官方 MCP 文件系统服务，支持目录与文件高级读写",
    ja: { name: "ファイルシステム拡張 (Filesystem)", description: "公式 MCP ファイルシステムサーバー。ディレクトリとファイルの高度な読み書きに対応" },
    category: "filesystem",
    config: {
      id: "filesystem",
      name: "文件系统服务",
      description: "官方本地文件系统扩展工具集",
      enabled: true,
      transport: {
        type: "stdio",
        command: "npx",
        args: ["-y", "@modelcontextprotocol/server-filesystem", "."],
        env: {},
      },
    },
  },
  {
    id: "git",
    name: "Git 仓库服务",
    description: "官方 Git 仓库工具，支持日志、分支与差异检索",
    ja: { name: "Git リポジトリ", description: "公式 Git ツール。ログ、ブランチ、差分の検索に対応" },
    category: "developer",
    config: {
      id: "git",
      name: "Git 仓库服务",
      description: "官方 Git 本地版本库分析与操作",
      enabled: true,
      transport: {
        type: "stdio",
        command: "npx",
        args: ["-y", "@modelcontextprotocol/server-git"],
        env: {},
      },
    },
  },
  {
    id: "remote_http",
    name: "远程 Streamable HTTP 服务",
    description: "通过标准 MCP Streamable HTTP 协议连接远程工具网关",
    ja: { name: "リモート Streamable HTTP サーバー", description: "標準の MCP Streamable HTTP プロトコルでリモートツールゲートウェイに接続します" },
    category: "general",
    config: {
      id: "remote_http",
      name: "远程 Streamable HTTP 服务",
      description: "基于 Streamable HTTP (2025-03-26) 的远程 MCP 服务端",
      enabled: true,
      transport: {
        type: "streamable_http",
        url: "http://127.0.0.1:8000/mcp",
        headers: {},
      },
    },
  },
  {
    id: "remote_sse",
    name: "远程长驻 SSE 服务",
    description: "连接局域网或云端提供的长驻 MCP HTTP+SSE 端点",
    ja: { name: "リモート常駐 SSE サーバー", description: "LAN やクラウドで提供される常駐 MCP HTTP+SSE エンドポイントに接続します" },
    category: "general",
    config: {
      id: "remote_sse",
      name: "远程 MCP SSE 服务",
      description: "通过长驻 HTTP/SSE 协议连接的独立 MCP 服务端",
      enabled: true,
      transport: {
        type: "sse",
        url: "http://127.0.0.1:8000/sse",
        headers: {},
      },
    },
  },
];

/** 解析形如 mcp__server_id__tool_name 的工具名 */
export function parseMcpToolName(
  toolName: string,
): { isMcp: boolean; serverId?: string; originalToolName?: string } {
  if (!toolName.startsWith("mcp__")) {
    return { isMcp: false };
  }
  const parts = toolName.split("__");
  if (parts.length >= 3) {
    return {
      isMcp: true,
      serverId: parts[1],
      originalToolName: parts.slice(2).join("__"),
    };
  }
  return { isMcp: true };
}
