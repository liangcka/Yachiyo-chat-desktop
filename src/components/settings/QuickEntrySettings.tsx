import { useEffect, useState } from "react";
import type { Locale } from "../../domain/chat";
import { quickEntryCopy } from "../../features/quick-entry/copy";
import { quickEntryBridge, type QuickEntryPreferences, type QuickEntryStatus } from "../../services/desktop-bridge";

export function QuickEntrySettings({ locale }: { locale: Locale }) {
  const [status, setStatus] = useState<QuickEntryStatus>();
  const [draft, setDraft] = useState<QuickEntryPreferences>();
  const [saving, setSaving] = useState(false);
  const [error, setError] = useState<"invalid" | "storage" | "loadError" | "openError">();
  const t = quickEntryCopy(locale);

  useEffect(() => {
    let disposed = false;
    void quickEntryBridge.status().then((next) => {
      if (disposed) return;
      setStatus(next);
      setDraft(next.preferences);
    }).catch(() => {
      if (!disposed) setError("loadError");
    });
    return () => { disposed = true; };
  }, []);

  const save = async () => {
    if (!draft || saving) return;
    setSaving(true);
    setError(undefined);
    try {
      const next = await quickEntryBridge.save(draft);
      setStatus(next);
      setDraft(next.preferences);
    } catch (reason) {
      setError(reason === "invalid" ? "invalid" : "storage");
    } finally {
      setSaving(false);
    }
  };
  const statusText = status?.issue ? t[status.issue] : status?.activeShortcut
    ? t.active(status.activeShortcut) : status ? t.disabled : t.loading;

  return (
    <section className="settings-card-group" aria-label={t.title}>
      <h4 className="settings-card-group__title">{t.title}</h4>
      <div className="settings-item-card">
        <div className="settings-item-card__lead">
          <span className="settings-item-card__desc" role="status">
            {error ? t[error] : statusText}
            {status?.issue && status.activeShortcut ? ` ${t.active(status.activeShortcut)}` : ""}
          </span>
          {draft && (
            <fieldset className="settings-desktop-fields" disabled={saving}>
              <label>
                <input checked={draft.enabled} onChange={(event) => setDraft({ ...draft, enabled: event.target.checked })} type="checkbox" />
                {t.enable}
              </label>
              <label className="settings-desktop-fields__shortcut">
                {t.shortcut}
                <input className="settings-user-input" maxLength={80} onChange={(event) => setDraft({ ...draft, shortcut: event.target.value })}
                  placeholder="Alt+Space" spellCheck={false} title={t.hint} value={draft.shortcut} />
              </label>
              <small>{t.hint}</small>
              {status?.contextSupported && (
                <>
                  <label>
                    <input checked={draft.clipboard} onChange={(event) => setDraft({ ...draft, clipboard: event.target.checked })} type="checkbox" />
                    {t.clipboardToggle}
                  </label>
                  <label>
                    <input checked={draft.windowTitle} onChange={(event) => setDraft({ ...draft, windowTitle: event.target.checked })} type="checkbox" />
                    {t.windowTitleToggle}
                  </label>
                </>
              )}
            </fieldset>
          )}
          <div className="settings-desktop-actions">
            {draft && <button className="settings-btn settings-btn--primary" disabled={saving} onClick={() => void save()} type="button">{t.save}</button>}
            <button className="settings-btn" onClick={() => {
              void quickEntryBridge.open().catch(() => setError("openError"));
            }} type="button">{t.open}</button>
          </div>
        </div>
      </div>
    </section>
  );
}
