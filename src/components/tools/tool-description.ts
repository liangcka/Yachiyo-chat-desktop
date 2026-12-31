import type { Locale, ToolStep } from "../../domain/chat";
import { projectToolStep } from "../../domain/tool-projection";

/**
 * 安全提取 URL 里的域名
 */
function extractDomain(rawUrl: string): string {
  try {
    const candidate = rawUrl.includes("://") ? rawUrl : `https://${rawUrl}`;
    const parsed = new URL(candidate);
    return parsed.hostname || rawUrl;
  } catch {
    return rawUrl;
  }
}

/** 连续只读步骤合并后的一行摘要，例如“查看了 3 个文件，搜索 1 次”；反复读取同一个文件只算一个 */
export function formatReadSummary(steps: ReadonlyArray<ToolStep>, locale: Locale): string {
  const isJa = locale === "ja-JP";
  const files = new Set<string>();
  const directories = new Set<string>();
  let searches = 0;
  let git = 0;
  for (const step of steps) {
    const { kind, name, path } = projectToolStep(step);
    if (kind === "search") searches += 1;
    else if (kind === "git") git += 1;
    else (name === "list_directory" ? directories : files).add(path ?? step.id);
  }
  const viewed = isJa
    ? [files.size > 0 ? `${files.size} 個のファイル` : "", directories.size > 0 ? `${directories.size} 個のフォルダー` : ""].filter(Boolean).join("と ")
    : [files.size > 0 ? `${files.size} 个文件` : "", directories.size > 0 ? `${directories.size} 个目录` : ""].filter(Boolean).join("和 ");
  return [
    viewed === "" ? "" : isJa ? `${viewed}を確認` : `查看了 ${viewed}`,
    searches === 0 ? "" : isJa ? `${searches} 回検索` : `搜索 ${searches} 次`,
    git === 0 ? "" : isJa ? `Git を ${git} 回確認` : `查看 Git ${git} 次`,
  ].filter(Boolean).join(isJa ? "、" : "，");
}

/**
 * 将工具调用转换为用户友好的一行动词化描述
 *
 * 映射规则：
 * - read_file → "读取 <路径>" / "<路径> を読み込み"
 * - list_directory → "查看 <路径>" / "<路径> を表示"
 * - glob → "查找文件 <模式>" / "<模式> のファイルを検索"
 * - grep → "搜索 <正则>" / "<正则> を検索"
 * - write_file / edit_file → "编辑 <路径>" / "<路径> を編集"
 * - run_command → "运行 `<命令>`" / "`<命令>` を実行"
 * - web_fetch → "抓取 <域名>" / "<域名> を取得"
 * - web_search → "搜索 <关键词>" / "<关键词> を検索"
 * - git_status → "查看 Git 状态" / "Git ステータスを確認"
 * - git_diff → "查看 Git 差异" / "Git 差分を確認"
 * - todo_write → "更新任务清单" / "タスク一覧を更新"
 * - task → "子 Agent · <简称>" / "サブエージェント · <简称>"
 * - read_guideline → "查阅准则 <id>" / "ガイドライン <id> を確認"
 * - mcp__<服务>__<操作> → "<服务> · <操作>"
 */
export function formatToolDescription(
  toolName: string,
  args?: Record<string, unknown>,
  locale: Locale = "zh-CN",
): string {
  const isJa = locale === "ja-JP";

  if (toolName.startsWith("mcp__")) {
    const parts = toolName.split("__");
    const service = parts[1] || "mcp";
    const action = parts.slice(2).join("__") || parts[1] || toolName;
    return `${service} · ${action}`;
  }

  switch (toolName) {
    case "read_file": {
      const path = typeof args?.path === "string" ? args.path : (typeof args?.file_path === "string" ? args.file_path : "");
      if (path) {
        return isJa ? `${path} を読み込み` : `读取 ${path}`;
      }
      return isJa ? "ファイルを読み込み" : "读取文件";
    }

    case "list_directory": {
      const path = typeof args?.path === "string" ? args.path : (typeof args?.dir_path === "string" ? args.dir_path : "");
      if (path) {
        return isJa ? `${path} を表示` : `查看 ${path}`;
      }
      return isJa ? "ディレクトリを表示" : "查看目录";
    }

    case "glob": {
      const pattern = typeof args?.pattern === "string" ? args.pattern : "";
      if (pattern) {
        return isJa ? `${pattern} のファイルを検索` : `查找文件 ${pattern}`;
      }
      return isJa ? "ファイルを検索" : "查找文件";
    }

    case "grep": {
      const pattern = typeof args?.pattern === "string" ? args.pattern : "";
      if (pattern) {
        return isJa ? `\`${pattern}\` を検索` : `搜索 \`${pattern}\``;
      }
      return isJa ? "コードを検索" : "搜索代码";
    }

    case "write_file":
    case "edit_file": {
      const path = typeof args?.path === "string" ? args.path : (typeof args?.file_path === "string" ? args.file_path : "");
      if (path) {
        return isJa ? `${path} を編集` : `编辑 ${path}`;
      }
      return isJa ? "ファイルを編集" : "编辑文件";
    }

    case "run_command": {
      const command = typeof args?.command === "string" ? args.command : (typeof args?.cmd === "string" ? args.cmd : "");
      if (command) {
        return isJa ? `\`${command}\` を実行` : `运行 \`${command}\``;
      }
      return isJa ? "コマンドを実行" : "运行命令";
    }

    case "web_fetch": {
      const url = typeof args?.url === "string" ? args.url : "";
      if (url) {
        const domain = extractDomain(url);
        return isJa ? `${domain} を取得` : `抓取 ${domain}`;
      }
      return isJa ? "ウェブページを取得" : "抓取网页";
    }

    case "web_search": {
      const query = typeof args?.query === "string" ? args.query : "";
      if (query) {
        return isJa ? `「${query}」をウェブ検索` : `联网搜索「${query}」`;
      }
      return isJa ? "ウェブ検索" : "联网搜索";
    }

    case "git_status":
      return isJa ? "Git ステータスを確認" : "查看 Git 状态";

    case "git_diff":
      return isJa ? "Git 差分を確認" : "查看 Git 差异";

    case "todo_write":
      return isJa ? "タスク一覧を更新" : "更新任务清单";

    case "task": {
      const label = typeof args?.description === "string" ? args.description.trim() : "";
      const prefix = isJa ? "サブエージェント" : "子 Agent";
      return label ? `${prefix} · ${label}` : prefix;
    }

    case "read_guideline": {
      const name = typeof args?.name === "string" ? args.name : "";
      if (name) {
        return isJa ? `ガイドライン ${name} を確認` : `查阅准则 ${name}`;
      }
      return isJa ? "ガイドラインを確認" : "查阅准则";
    }

    default:
      return toolName;
  }
}
