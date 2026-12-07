import { useEffect, useRef, useState } from "react";
import { ArrowUp, X } from "lucide-react";
import type { Locale } from "../../domain/chat";
import { LOCALE_MIRROR_KEY } from "../../i18n/locale-context";
import { quickEntryBridge, type QuickEntryContext } from "../../services/desktop-bridge";
import { quickEntryCopy } from "./copy";

const emptyContext: QuickEntryContext = { clipboard: null, windowTitle: null };

function mirroredLocale(): Locale {
  try {
    return localStorage.getItem(LOCALE_MIRROR_KEY) === "ja-JP" ? "ja-JP" : "zh-CN";
  } catch {
    return "zh-CN";
  }
}

export function QuickEntryWindow() {
  const [locale, setLocale] = useState(mirroredLocale);
  const [text, setText] = useState("");
  const [context, setContext] = useState(emptyContext);
  const [includeClipboard, setIncludeClipboard] = useState(false);
  const [includeTitle, setIncludeTitle] = useState(false);
  const [sending, setSending] = useState(false);
  const [error, setError] = useState<"busy" | "submitError">();
  const input = useRef<HTMLTextAreaElement>(null);
  const submitting = useRef(false);
  const t = quickEntryCopy(locale);

  useEffect(() => {
    let disposed = false;
    let revision = 0;
    let unlisten: (() => void) | undefined;
    const focus = () => {
      if (disposed || !document.hasFocus()) return;
      const request = ++revision;
      setLocale(mirroredLocale());
      input.current?.focus({ preventScroll: true });
      void quickEntryBridge.context().then((snapshot) => {
        if (request === revision) setContext(snapshot);
      }).catch(() => undefined);
    };
    const blur = () => {
      revision++;
      setContext(emptyContext);
      setIncludeClipboard(false);
      setIncludeTitle(false);
    };
    const escape = (event: KeyboardEvent) => {
      if (event.key !== "Escape" || event.isComposing || event.keyCode === 229) return;
      event.preventDefault();
      void quickEntryBridge.hide().catch(() => undefined);
    };
    window.addEventListener("focus", focus);
    window.addEventListener("blur", blur);
    window.addEventListener("keydown", escape);
    void quickEntryBridge.listenForFocus(focus).then((cleanup) => {
      if (disposed) cleanup();
      else unlisten = cleanup;
    }).catch(() => undefined);
    focus();
    return () => {
      disposed = true;
      revision++;
      window.removeEventListener("focus", focus);
      window.removeEventListener("blur", blur);
      window.removeEventListener("keydown", escape);
      unlisten?.();
    };
  }, []);

  useEffect(() => {
    document.documentElement.lang = locale;
  }, [locale]);

  const hide = () => void quickEntryBridge.hide().catch(() => undefined);
  const submit = async () => {
    if (submitting.current || !text.trim()) return;
    submitting.current = true;
    setSending(true);
    setError(undefined);
    const prompt = [
      text.trim(),
      includeTitle && context.windowTitle && `[${t.windowTitle}]\n${context.windowTitle}`,
      includeClipboard && context.clipboard && `[${t.clipboard}]\n${context.clipboard}`,
    ].filter(Boolean).join("\n\n");
    try {
      await quickEntryBridge.submit(prompt);
      setText("");
    } catch (reason) {
      setError(reason === "busy" ? "busy" : "submitError");
    } finally {
      submitting.current = false;
      setSending(false);
    }
  };

  return (
    <form
      aria-label={t.title}
      className="quick-entry"
      onSubmit={(event) => {
        event.preventDefault();
        void submit();
      }}
    >
      <header className="quick-entry__header">
        <span>{t.title}</span>
        <button aria-label={t.close} className="quick-entry__close" onClick={hide} type="button">
          <X aria-hidden="true" size={17} />
        </button>
      </header>
      <textarea
        aria-label={t.title}
        maxLength={16000}
        onChange={(event) => {
          setText(event.currentTarget.value);
          if (error) setError(undefined);
        }}
        onKeyDown={(event) => {
          if (event.key !== "Enter" || event.shiftKey || event.nativeEvent.isComposing
            || event.nativeEvent.keyCode === 229) return;
          event.preventDefault();
          void submit();
        }}
        placeholder={t.placeholder}
        readOnly={sending}
        ref={input}
        rows={2}
        value={text}
      />
      {(context.clipboard || context.windowTitle) && (
        <div className="quick-entry__context">
          {context.clipboard && (
            <button aria-pressed={includeClipboard} onClick={() => setIncludeClipboard(!includeClipboard)}
              title={context.clipboard.slice(0, 120)} type="button">
              <strong>{t.clipboard}</strong> {context.clipboard}
            </button>
          )}
          {context.windowTitle && (
            <button aria-pressed={includeTitle} onClick={() => setIncludeTitle(!includeTitle)}
              title={context.windowTitle} type="button">
              <strong>{t.windowTitle}</strong> {context.windowTitle}
            </button>
          )}
        </div>
      )}
      <footer className="quick-entry__footer">
        <span role={error ? "alert" : undefined}>{error ? t[error] : t.keys}</span>
        <button aria-label={t.send} className="quick-entry__send" disabled={sending || !text.trim()} type="submit">
          <ArrowUp aria-hidden="true" size={18} />
        </button>
      </footer>
    </form>
  );
}
