import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { readWorkspaceFile, writeWorkspaceFile, type WorkspaceFileView } from "../services/desktop-bridge";
import { emitWorkspaceFilesChanged, subscribeWorkspaceFilesChanged } from "../services/workspace-events";
import { forgetFile, rememberFile } from "../features/palette/file-index";

/** 超过该体积的文件以只读打开，避免 Monaco 大文档卡顿（1MB） */
const READ_ONLY_LIMIT_BYTES = 1024 * 1024;

export interface EditorFileTab {
  kind: "file";
  /** 标签身份：工作区 + 相对路径。不同项目里的同名文件是两个标签，读写各自落到所属项目 */
  key: string;
  /** 标签所属工作区（原生层规范路径） */
  workspace: string;
  /** 工作区相对路径，统一 `/` 分隔 */
  path: string;
  /** 编辑器当前内容（model 变更时同步） */
  content: string;
  /** 上次保存（或读盘）内容；dirty = content !== savedContent */
  savedContent: string;
  /** savedContent 对应的磁盘版本摘要，保存时据此核对；新文件缺省 */
  digest?: string;
  /** 原文件带 UTF-8 BOM，保存时保留 */
  bom: boolean;
  /** 只读：大文件或非 UTF-8 编码（保存会改变编码） */
  readOnly: boolean;
  readOnlyReason?: "large" | "encoding";
  /** 磁盘上的文件已被别处修改，本地修改未保存：需要重新加载，不能直接覆盖 */
  conflict?: string | undefined;
  /** 上次保存失败的原因（文件被占用、没有权限等），保存成功后清除 */
  saveError?: string | undefined;
  /** 从磁盘重新加载的次数；编辑器据此重建内容模型 */
  revision: number;
}

/** 文件中的一处位置，行列从 1 起算；给出结束位置时选中这一段 */
export interface EditorLocation {
  line: number;
  column?: number;
  endLine?: number;
  endColumn?: number;
}

export interface EditorReveal {
  key: string;
  /** 缺省时保持原来的光标与滚动位置，只把焦点交给编辑器 */
  location?: EditorLocation;
  /** 递增序号：重复跳到同一位置也要重新定位 */
  sequence: number;
}

export interface OpenFileOptions {
  /** 打开后跳到这里 */
  location?: EditorLocation;
  /** 把焦点交给编辑器，默认只在跳转时 */
  focus?: boolean;
  /** 文件所属项目，默认当前项目 */
  workspace?: string;
}

export interface EditorWorkspaceController {
  /** 当前项目的标签；其他项目的标签保留在内存中，切回该项目时重新显示 */
  tabs: EditorFileTab[];
  activePath: string | null;
  activeTab: EditorFileTab | null;
  dirtyCount: number;
  /** 所有项目中有未保存修改的标签 */
  unsavedTabs: readonly EditorFileTab[];
  saving: boolean;
  /** 最近一次要求定位的位置，由编辑器在对应标签显示后跳转 */
  reveal: EditorReveal | null;
  /** 打开项目中的文件：已存在则激活，否则读取完整原文新开标签。读不到时返回 false，当前标签不变 */
  openFile: (path: string, options?: OpenFileOptions) => Promise<boolean>;
  closeTab: (key: string) => void;
  /** 检查点恢复后丢弃该项目的全部缓冲，避免旧内容覆盖恢复后的文件。 */
  resetTabs: (workspace?: string | null) => void;
  setActive: (key: string) => void;
  /** Monaco model → state 单向同步入口（readOnly 文件忽略） */
  updateContent: (key: string, content: string) => void;
  /** Ctrl+S 保存：核对磁盘版本后写回标签所属的项目；版本已变化时标记冲突且不覆盖 */
  saveTab: (key: string) => Promise<boolean>;
  /** 放弃本地修改，从磁盘重新加载；读取期间新输入的内容不在此列。读取失败时标签保持原样并返回原因 */
  reloadTab: (key: string) => Promise<string | undefined>;
  /** 标签仍是这份内容，并且已经写入磁盘 */
  isSaved: (key: string, content: string) => boolean;
}

/** 规范化路径分隔符：文件树/工具侧统一以 `/` 存储与通信 */
function normalizePath(path: string): string {
  return path.replace(/\\/g, "/");
}

/** 项目内的绝对路径换成相对路径，同一个文件只对应一个标签 */
function workspacePath(workspace: string, path: string): string {
  const normalized = normalizePath(path).replace(/^\.\//u, "");
  const root = `${normalizePath(workspace).replace(/\/+$/u, "")}/`;
  return normalized.toLowerCase().startsWith(root.toLowerCase()) ? normalized.slice(root.length) : normalized;
}

export function editorTabKey(workspace: string, path: string): string {
  return `${workspace}\u0000${normalizePath(path)}`;
}

function readOnlyReason(content: string, lossless: boolean): EditorFileTab["readOnlyReason"] {
  if (!lossless) return "encoding";
  return content.length > READ_ONLY_LIMIT_BYTES ? "large" : undefined;
}

type DiskContent = Omit<EditorFileTab, "kind" | "key" | "workspace" | "path" | "revision">;

function diskContent(file: WorkspaceFileView): DiskContent {
  const reason = readOnlyReason(file.content, file.lossless);
  return {
    content: file.content,
    savedContent: file.content,
    ...(file.digest !== undefined ? { digest: file.digest } : {}),
    bom: file.bom,
    readOnly: reason !== undefined,
    ...(reason !== undefined ? { readOnlyReason: reason } : {}),
  };
}

/** 用磁盘内容替换标签（丢弃本地修改）；revision 递增后编辑器重建内容模型 */
function reloaded({ key, workspace, path, revision }: EditorFileTab, content: DiskContent): EditorFileTab {
  return { kind: "file", key, workspace, path, revision: revision + 1, ...content };
}

export function useEditorWorkspace(workspace: string | null): EditorWorkspaceController {
  const [allTabs, setAllTabs] = useState<EditorFileTab[]>([]);
  /** 各项目各自记住激活的标签 */
  const [activeKeys, setActiveKeys] = useState<Readonly<Record<string, string>>>({});
  const [saving, setSaving] = useState(false);
  const [reveal, setReveal] = useState<EditorReveal | null>(null);
  /** 每次打开或切换标签递增：读取较慢的旧请求完成后只加入标签，不抢走用户后来选中的标签 */
  const activationRef = useRef(0);
  /** 各项目的读取代次：恢复检查点后作废该项目仍在进行的旧读取 */
  const revisionsRef = useRef(new Map<string, number>());
  /** 与 allTabs 同步更新，保存、读取等操作在等待之后据此看到最新的标签 */
  const tabsRef = useRef(allTabs);
  const updateTabs = useCallback((update: (current: EditorFileTab[]) => EditorFileTab[]) => {
    tabsRef.current = update(tabsRef.current);
    setAllTabs(tabsRef.current);
  }, []);
  /** 各标签正在进行的保存 */
  const savesRef = useRef(new Map<string, Promise<boolean>>());

  const tabs = useMemo(
    () => (workspace === null ? [] : allTabs.filter((tab) => tab.workspace === workspace)),
    [allTabs, workspace],
  );

  const activeTab = useMemo(() => {
    if (workspace === null) return null;
    const key = activeKeys[workspace];
    return tabs.find((tab) => tab.key === key) ?? null;
  }, [activeKeys, tabs, workspace]);

  const dirtyCount = useMemo(() => tabs.filter((t) => t.content !== t.savedContent).length, [tabs]);

  const unsavedTabs = useMemo(() => allTabs.filter((t) => t.content !== t.savedContent), [allTabs]);

  const isSaved = useCallback((key: string, content: string) => {
    const tab = tabsRef.current.find((t) => t.key === key);
    return tab !== undefined && tab.content === content && tab.savedContent === content;
  }, []);

  /** 给出 replacing 时，只在它仍是当前标签的情况下切换 */
  const activate = useCallback((tabWorkspace: string, key: string | null, replacing?: string) => {
    setActiveKeys((current) => {
      if (replacing !== undefined && current[tabWorkspace] !== replacing) return current;
      const next = { ...current };
      if (key === null) delete next[tabWorkspace];
      else next[tabWorkspace] = key;
      return next;
    });
  }, []);

  const loadFromDisk = useCallback(async (tabWorkspace: string, path: string): Promise<DiskContent | undefined> => {
    const file = await readWorkspaceFile(tabWorkspace, path);
    return "error" in file || !file.present ? undefined : diskContent(file);
  }, []);

  const openFile = useCallback(
    async (path: string, { location, focus = location !== undefined, workspace: target }: OpenFileOptions = {}) => {
      const tabWorkspace = target ?? workspace;
      if (tabWorkspace === null) return false;
      const revision = revisionsRef.current.get(tabWorkspace) ?? 0;
      const normalized = workspacePath(tabWorkspace, path);
      const key = editorTabKey(tabWorkspace, normalized);
      const sequence = ++activationRef.current;
      const show = () => {
        activate(tabWorkspace, key);
        rememberFile(tabWorkspace, normalized);
        if (focus) setReveal({ key, sequence, ...(location !== undefined ? { location } : {}) });
      };
      if (tabsRef.current.some((t) => t.key === key)) {
        show();
        return true;
      }

      const loaded = await loadFromDisk(tabWorkspace, normalized);
      if (loaded === undefined) forgetFile(tabWorkspace, normalized);
      if (loaded === undefined || revision !== (revisionsRef.current.get(tabWorkspace) ?? 0)) return false;
      updateTabs((current) => {
        if (current.some((t) => t.key === key)) return current;
        return [...current, { kind: "file" as const, key, workspace: tabWorkspace, path: normalized, revision: 0, ...loaded }];
      });
      if (sequence === activationRef.current) show();
      return true;
    },
    [activate, loadFromDisk, updateTabs, workspace],
  );

  const closeTab = useCallback(
    (key: string) => {
      const tab = tabsRef.current.find((t) => t.key === key);
      if (tab === undefined) return;
      const siblings = tabsRef.current.filter((t) => t.workspace === tab.workspace);
      const index = siblings.findIndex((t) => t.key === key);
      const remaining = siblings.filter((t) => t.key !== key);
      updateTabs((current) => current.filter((t) => t.key !== key));
      activate(tab.workspace, remaining[Math.min(index, remaining.length - 1)]?.key ?? null, key);
    },
    [activate, updateTabs],
  );

  const updateContent = useCallback((key: string, content: string) => {
    updateTabs((current) => {
      const tab = current.find((t) => t.key === key);
      if (tab === undefined || tab.readOnly || tab.content === content) return current;
      return current.map((t) => (t.key === key ? { ...t, content } : t));
    });
  }, [updateTabs]);

  const writeTab = useCallback(
    async (key: string) => {
      const tab = tabsRef.current.find((t) => t.key === key);
      if (tab === undefined || tab.readOnly || tab.conflict !== undefined) return false;

      setSaving(true);
      try {
        const result = await writeWorkspaceFile(tab.workspace, tab.path, tab.content, tab.digest, tab.bom);
        if (!result.ok) {
          const failure = result.conflict ? { conflict: result.error } : { saveError: result.error };
          updateTabs((current) => current.map((t) => (t.key === key ? { ...t, ...failure } : t)));
          return false;
        }
        updateTabs((current) => current.map((t) => {
          if (t.key !== key) return t;
          const next = { ...t, savedContent: tab.content, saveError: undefined };
          if (result.digest !== null) next.digest = result.digest;
          return next;
        }));
        emitWorkspaceFilesChanged({ workspace: tab.workspace, paths: [tab.path] });
        return true;
      } finally {
        setSaving(false);
      }
    },
    [updateTabs],
  );

  const saveTab = useCallback(
    (key: string) => {
      // 写完才知道新的版本摘要。磁盘较慢时连按 Ctrl+S，同时写会把自己刚存的内容当成别处的修改
      const save = (savesRef.current.get(key) ?? Promise.resolve(true)).then(() => writeTab(key));
      savesRef.current.set(key, save);
      return save.finally(() => {
        if (savesRef.current.get(key) === save) savesRef.current.delete(key);
      });
    },
    [writeTab],
  );

  /** 读盘之后更新标签，before 是开始读取时的样子；discard：用户已决定放弃那时的修改 */
  const settle = useCallback((before: EditorFileTab, file: WorkspaceFileView, discard: boolean) => {
    const latest = tabsRef.current.find((t) => t.key === before.key);
    // 读取期间保存过或正在保存时，读到的可能是更早的版本，也可能就是自己刚写的，以保存的结果为准
    if (latest === undefined || latest.digest !== before.digest || savesRef.current.has(before.key)) return;
    const replace = (next: EditorFileTab) => updateTabs((current) => current.map((t) => (t.key === before.key ? next : t)));
    const abandoned = discard && latest.content === before.content;
    if (!abandoned && latest.digest === file.digest) {
      if (latest.conflict !== undefined) replace({ ...latest, conflict: undefined });
    } else if (!abandoned && latest.content !== latest.savedContent) {
      replace({ ...latest, conflict: "文件已在别处被修改，本地修改尚未保存。" });
    } else if (file.present) replace(reloaded(latest, diskContent(file)));
    else closeTab(before.key);
  }, [closeTab, updateTabs]);

  const reloadTab = useCallback(
    async (key: string) => {
      const tab = tabsRef.current.find((t) => t.key === key);
      if (tab === undefined) return undefined;
      const file = await readWorkspaceFile(tab.workspace, tab.path);
      if ("error" in file) {
        // 提示条要说明这次为什么没有成功
        updateTabs((current) => current.map((t) => (t.key === key && t.conflict !== undefined ? { ...t, conflict: file.error } : t)));
        return file.error;
      }
      settle(tab, file, true);
      return undefined;
    },
    [settle, updateTabs],
  );

  // 文件在别处被修改（撤销任务改动、恢复检查点等）：未修改的标签直接重新加载，
  // 有未保存修改的标签标记冲突，不替换用户正在编辑的内容
  useEffect(() => subscribeWorkspaceFilesChanged((event) => {
    for (const tab of tabsRef.current) {
      if (tab.workspace !== event.workspace) continue;
      if (event.paths !== undefined && !event.paths.includes(tab.path)) continue;
      // 正在保存的标签以保存的结果为准：保存自己也会发出这个通知，这时读到的内容分不清是谁写的
      if (savesRef.current.has(tab.key)) continue;
      void readWorkspaceFile(tab.workspace, tab.path).then((file) => {
        if (!("error" in file)) settle(tab, file, false);
      });
    }
  }), [settle]);

  const setActive = useCallback(
    (key: string) => {
      const tab = tabsRef.current.find((t) => t.key === key);
      if (tab === undefined) return;
      activationRef.current += 1;
      activate(tab.workspace, key);
    },
    [activate],
  );

  const resetTabs = useCallback(
    (target: string | null = workspace) => {
      if (target === null) return;
      revisionsRef.current.set(target, (revisionsRef.current.get(target) ?? 0) + 1);
      updateTabs((current) => current.filter((t) => t.workspace !== target));
      activate(target, null);
    },
    [activate, updateTabs, workspace],
  );

  return {
    tabs,
    activePath: activeTab?.path ?? null,
    activeTab,
    dirtyCount,
    unsavedTabs,
    saving,
    reveal,
    openFile,
    closeTab,
    resetTabs,
    setActive,
    updateContent,
    saveTab,
    reloadTab,
    isSaved,
  };
}
