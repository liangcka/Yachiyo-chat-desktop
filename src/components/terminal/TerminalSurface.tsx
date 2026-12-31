import { useEffect, useEffectEvent, useImperativeHandle, useRef, type Ref } from "react";
import { Terminal, type ITheme } from "@xterm/xterm";
import { FitAddon } from "@xterm/addon-fit";
import { Unicode11Addon } from "@xterm/addon-unicode11";
import { WebLinksAddon } from "@xterm/addon-web-links";
import { openExternalUrl } from "../../services/desktop-bridge";
import { terminalClient } from "../../services/terminal-client";
import "@xterm/xterm/css/xterm.css";

function palette(host: HTMLElement, dark: boolean): ITheme {
  const style = getComputedStyle(host);
  return {
    background: style.getPropertyValue("--space-0").trim(),
    foreground: style.getPropertyValue("--text-primary").trim(),
    cursor: style.getPropertyValue("--text-primary").trim(),
    selectionBackground: dark ? "#52669a99" : "#86afff80",
    ...(dark ? {
      black: "#83859b", red: "#ff858b", green: "#78dba0", yellow: "#eac46f",
      blue: "#86acff", magenta: "#d69ef7", cyan: "#67d4de", white: "#d8d9ea",
      brightBlack: "#a3a6bd", brightRed: "#ffa5ac", brightGreen: "#9cefb7", brightYellow: "#ffe094",
      brightBlue: "#a6c7ff", brightMagenta: "#e6bcff", brightCyan: "#9cecf0", brightWhite: "#ffffff",
    } : {
      black: "#22232b", red: "#a51d32", green: "#176133", yellow: "#794d04",
      blue: "#1a4caf", magenta: "#863393", cyan: "#00606c", white: "#505362",
      brightBlack: "#666977", brightRed: "#bf2441", brightGreen: "#08723b", brightYellow: "#906003",
      brightBlue: "#215fce", brightMagenta: "#9c37ad", brightCyan: "#006f7b", brightWhite: "#646570",
    }),
  };
}

function excerpt(term: Terminal): string {
  const selection = term.getSelection();
  if (selection) return selection;
  const buffer = term.buffer.active;
  let result = "";
  let lines = 0;
  for (let i = buffer.length - 1; i >= 0 && lines < 50 && result.length <= 8000; i--) {
    const line = buffer.getLine(i);
    if (!line) continue;
    const text = line.translateToString(true);
    if (!result && !text) continue;
    result = text + result;
    if (!line.isWrapped) {
      lines++;
      result = "\n" + result;
    }
  }
  return result.replace(/^\n/, "");
}

export interface SurfaceHandle {
  excerpt: () => string;
  focus: () => void;
}

interface Props {
  ref?: Ref<SurfaceHandle>;
  id: number;
  active: boolean;
  focusRequest: number;
  theme: "dark" | "light";
  onExit: (code: number) => void;
  onRestart: () => void;
  onTitle: (title: string) => void;
  onError: (error: unknown) => void;
}

export function TerminalSurface({ ref, id, active, focusRequest, theme, onExit, onRestart, onTitle, onError }: Props) {
  const host = useRef<HTMLDivElement>(null);
  const terminal = useRef<Terminal | null>(null);
  const report = useEffectEvent(onError);
  const exit = useEffectEvent(onExit);
  const restart = useEffectEvent(onRestart);
  const title = useEffectEvent(onTitle);

  useImperativeHandle(ref, () => ({
    excerpt: () => terminal.current ? excerpt(terminal.current) : "",
    focus: () => terminal.current?.focus(),
  }), []);

  useEffect(() => {
    const element = host.current!;
    const term = new Terminal({
      allowProposedApi: true, fontFamily: '"Cascadia Mono", Consolas, Menlo, monospace',
      fontSize: 13, scrollback: 5000, minimumContrastRatio: 4.5, cols: 100, rows: 28,
    });
    terminal.current = term;
    const fit = new FitAddon();
    term.loadAddon(fit);
    term.loadAddon(new Unicode11Addon());
    term.unicode.activeVersion = "11";
    term.loadAddon(new WebLinksAddon((event, url) => {
      if ((event.ctrlKey || event.metaKey) && /^https?:\/\//i.test(url)) void openExternalUrl(url);
    }));
    term.open(element);

    let disposed = false;
    let ended = false;
    let replaying = false;
    let writes = Promise.resolve();
    let resizeFrame = 0;
    let titleFrame = 0;
    const error = (reason: unknown) => { if (!disposed) report(reason); };
    // 串行提交以免并发 IPC 打乱输入顺序，包含输入法提交和光标位置应答。
    term.onData((data) => {
      if (replaying) return;
      if (ended) {
        if (data === "\r") restart();
        return;
      }
      writes = writes.then(() => terminalClient.write(id, data)).catch(error);
    });
    term.onTitleChange((next) => {
      cancelAnimationFrame(titleFrame);
      titleFrame = requestAnimationFrame(() => title(next.slice(0, 100)));
    });
    term.onResize(({ cols, rows }) => {
      if (!ended) void terminalClient.resize(id, cols, rows).catch(error);
    });
    const observer = new ResizeObserver(() => {
      cancelAnimationFrame(resizeFrame);
      resizeFrame = requestAnimationFrame(() => {
        if (element.clientWidth && element.clientHeight) fit.fit();
      });
    });
    observer.observe(element);
    const copy = () => navigator.clipboard.writeText(term.getSelection()).catch(error);
    const paste = () => navigator.clipboard.readText().then((text) => {
      if (!disposed && !ended) term.paste(text);
    }).catch(error);
    term.attachCustomKeyEventHandler((event) => {
      if (event.type !== "keydown" || event.isComposing || !event.ctrlKey || event.altKey || event.shiftKey) return true;
      const key = event.key.toLowerCase();
      if (key === "c" && term.getSelection()) {
        event.preventDefault();
        void copy();
        return false;
      }
      // 让 WebView 派发原生 paste，xterm 负责多行和括号粘贴模式。
      return key !== "v";
    });
    const contextMenu = (event: MouseEvent) => {
      event.preventDefault();
      event.stopPropagation();
      if (term.getSelection()) void copy();
      else void paste();
    };
    element.addEventListener("contextmenu", contextMenu, true);

    // StrictMode 会立即清理探测挂载，避免旧订阅在新订阅之后完成接入。
    let detach: (() => void) | undefined;
    queueMicrotask(() => {
      if (disposed) return;
      detach = terminalClient.attach(id, (packet, ack, replay) => {
        if (typeof packet === "number") {
          ended = true;
          exit(packet);
        } else {
          if (replay) replaying = true;
          term.write(packet, () => {
            replaying = false;
            ack();
          });
        }
      }, error);
    });
    return () => {
      disposed = true;
      detach?.();
      cancelAnimationFrame(resizeFrame);
      cancelAnimationFrame(titleFrame);
      observer.disconnect();
      element.removeEventListener("contextmenu", contextMenu, true);
      terminal.current = null;
      term.dispose();
    };
  }, [id]);

  useEffect(() => {
    if (terminal.current) terminal.current.options.theme = palette(host.current!, theme === "dark");
  }, [theme, id]);
  useEffect(() => {
    if (active) terminal.current?.focus();
  }, [active, focusRequest, id]);

  return <div className="terminal-surface" hidden={!active} ref={host} />;
}
