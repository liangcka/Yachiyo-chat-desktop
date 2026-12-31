import { useEffect, useImperativeHandle, useRef, useState, type Ref } from "react";
import { ChevronDown, CopyPlus, PanelBottomClose, Plus, X } from "lucide-react";
import { getProjectDisplayName, sameWorkspace } from "../../services/project-manager";
import { terminalClient, type Shell, type TerminalInfo } from "../../services/terminal-client";
import { emitWorkspaceFilesChanged } from "../../services/workspace-events";
import DragHandle from "../DragHandle";
import { referenceText, removeTab, tabTitle } from "./model";
import { TerminalSurface, type SurfaceHandle } from "./TerminalSurface";
import "./terminal.css";

interface Tab extends TerminalInfo {
  title?: string;
  alias?: string;
  exit?: number;
}

export interface TerminalPanelHandle {
  /** 在当前项目中新建一个终端标签 */
  create: () => void;
}

interface Props {
  ref?: Ref<TerminalPanelHandle>;
  open: boolean;
  focusRequest: number;
  workspace: string | null;
  theme: "dark" | "light";
  ja: boolean;
  onHide: () => void;
  onEmpty: () => void;
  onReference: (text: string) => void;
}

const heightKey = "yachiyo-terminal-height";

function clampHeight(value: number): number {
  return Math.max(144, Math.min(value, window.innerHeight * 0.7));
}

function storedHeight(): number {
  try { return clampHeight(Number(localStorage.getItem(heightKey)) || 280); }
  catch { return 280; }
}

function label(tab: Tab): string {
  return tab.alias || tab.title || tab.name;
}

export default function TerminalPanel({ ref, open, focusRequest, workspace, theme, ja, onHide, onEmpty, onReference }: Props) {
  const [height, setHeight] = useState(storedHeight);
  const [shells, setShells] = useState<Shell[]>([]);
  const [{ tabs, active }, setSessions] = useState<{ tabs: Tab[]; active: number | null }>({ tabs: [], active: null });
  const [renaming, setRenaming] = useState<number | null>(null);
  const [error, setError] = useState("");
  const [busy, setBusy] = useState(true);
  const [initialWorkspace] = useState(workspace);
  const surface = useRef<SurfaceHandle>(null);
  const current = tabs.find((tab) => tab.id === active);
  const report = (reason: unknown) => setError(String(reason));

  useEffect(() => {
    let alive = true;
    void Promise.all([terminalClient.list(), terminalClient.shells()]).then(async ([sessions, available]) => {
      if (!alive) return;
      setShells(available);
      const tabs = sessions.length ? sessions : [await terminalClient.open(initialWorkspace)];
      if (alive) setSessions({ tabs, active: tabs[0].id });
    }).catch((reason: unknown) => {
      if (alive) setError(String(reason));
    }).finally(() => { if (alive) setBusy(false); });
    return () => { alive = false; };
  }, [initialWorkspace]);

  function update(id: number, patch: Partial<Tab>) {
    setSessions((state) => ({
      ...state, tabs: state.tabs.map((tab) => tab.id === id ? { ...tab, ...patch } : tab),
    }));
  }

  async function create(shell?: string, previous?: Tab) {
    if (busy) return;
    setBusy(true);
    setError("");
    try {
      if (!previous) {
        const next = await terminalClient.open(workspace, shell);
        setSessions((state) => ({ tabs: [...state.tabs, next], active: next.id }));
        return;
      }
      // 先关后开，标签数达到上限时也能重启。新会话留在原来的位置。
      await terminalClient.close(previous.id);
      try {
        const next = await terminalClient.open(previous.workspace, shell);
        setSessions((state) => ({
          tabs: state.tabs.map((tab) => tab.id === previous.id ? { ...next, alias: previous.alias } : tab),
          active: next.id,
        }));
      } catch (reason) {
        setSessions((state) => removeTab(state.tabs, state.active, previous.id));
        throw reason;
      }
    } catch (reason) { report(reason); }
    finally { setBusy(false); }
  }

  useImperativeHandle(ref, () => ({ create: () => void create() }));

  async function close(id: number) {
    if (busy) return;
    setBusy(true);
    setError("");
    try {
      await terminalClient.close(id);
      setSessions((state) => removeTab(state.tabs, state.active, id));
      if (tabs.length === 1) onEmpty();
    } catch (reason) { report(reason); }
    finally { setBusy(false); }
  }

  const newLabel = ja ? "ターミナルを作成" : "新建终端";
  const shellLabel = ja ? "シェルを選んで作成" : "选择 Shell 并新建";
  const quote = ja ? "会話に引用" : "引用到对话";
  const collapse = ja ? "ターミナルを折りたたむ" : "收起终端";
  return (
    <section className="terminal-panel" data-terminal="" data-theme={theme} hidden={!open}
      aria-label={ja ? "ターミナル" : "终端"} style={{ height }}
      // 终端里的命令改了什么无从得知，离开终端去看别处时让各视图重新读取
      onBlur={(event) => {
        if (current?.workspace && !event.currentTarget.contains(event.relatedTarget)) emitWorkspaceFilesChanged({ workspace: current.workspace });
      }}>
      <DragHandle position="bottom"
        onDrag={(dy) => setHeight((value) => clampHeight(value - dy))}
        onDragEnd={() => setHeight((value) => {
          try { localStorage.setItem(heightKey, String(Math.round(value))); } catch { /* 存储受限时仅保留当前高度 */ }
          return value;
        })}
      />
      <div className="terminal-toolbar">
        <div className="terminal-tabs">
          {tabs.map((tab) => {
            const name = label(tab);
            const foreign = tab.workspace !== workspace && !sameWorkspace(tab.workspace, workspace);
            return (
              <div className="terminal-tab" key={tab.id} data-active={active === tab.id}>
                {renaming === tab.id ? (
                  <input defaultValue={name} maxLength={80} aria-label={ja ? "名前を変更" : "重命名终端"}
                    ref={(node) => { node?.select(); }}
                    onBlur={(event) => {
                      update(tab.id, { alias: event.target.value.trim() });
                      setRenaming(null);
                    }}
                    onKeyDown={(event) => {
                      if (event.nativeEvent.isComposing) return;
                      if (event.key === "Enter") event.currentTarget.blur();
                      if (event.key === "Escape") setRenaming(null);
                    }} />
                ) : (
                  <button type="button" title={tab.workspace ?? name} aria-pressed={active === tab.id}
                    onDoubleClick={() => setRenaming(tab.id)}
                    onClick={() => {
                      setSessions((state) => ({ ...state, active: tab.id }));
                      if (active === tab.id) surface.current?.focus();
                    }}>
                    {name}
                    {foreign ? <span> · {getProjectDisplayName(tab.workspace, ja ? "ja-JP" : "zh-CN")}</span> : null}
                  </button>
                )}
                <button type="button" disabled={busy} aria-label={ja ? `${name} を閉じる` : `关闭 ${name}`}
                  onClick={() => void close(tab.id)}><X size={13} /></button>
              </div>
            );
          })}
        </div>
        <button type="button" disabled={busy} title={newLabel} aria-label={newLabel} onClick={() => void create()}>
          <Plus size={16} />
        </button>
        <label className="terminal-shells" title={shellLabel}>
          <ChevronDown size={14} />
          <select aria-label={shellLabel} value="" disabled={busy} onChange={(event) => void create(event.target.value)}>
            <option value="" disabled>{shellLabel}</option>
            {shells.map((shell) => <option key={shell.id} value={shell.id}>{shell.name}</option>)}
          </select>
        </label>
        <button type="button" title={quote} aria-label={quote} disabled={!current} onClick={() => {
          const text = surface.current?.excerpt();
          if (current && text) onReference(referenceText(label(current), text, ja));
        }}><CopyPlus size={15} /><span>{quote}</span></button>
        <button type="button" title={collapse} aria-label={collapse} onClick={onHide}><PanelBottomClose size={15} /></button>
      </div>
      {error ? <div role="alert">{ja ? "ターミナルエラー" : "终端错误"} · {error}</div> : null}
      {tabs.map((tab) => (
        <TerminalSurface key={tab.id} ref={active === tab.id ? surface : undefined}
          id={tab.id} active={open && active === tab.id} theme={theme} focusRequest={focusRequest}
          onTitle={(title) => update(tab.id, { title: tabTitle(title) })}
          onExit={(exit) => update(tab.id, { exit })}
          onRestart={() => void create(tab.shell, tab)}
          onError={report}
        />
      ))}
      {current?.exit !== undefined ? (
        <div role="status">{ja ? `終了コード ${current.exit} · Enter で再起動` : `退出代码 ${current.exit} · 按 Enter 重新启动`}</div>
      ) : null}
    </section>
  );
}
