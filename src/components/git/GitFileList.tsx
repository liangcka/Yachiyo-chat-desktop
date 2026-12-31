import { useEffect, useRef } from "react";
import type { LineCount } from "../editor/diff-merge";
import { LineCounts } from "../editor/LineCounts";
import { canPick, describeChange, GIT_GROUPS, looksSecret, type GitRow } from "./git-rows";

const BADGE = { added: "A", untracked: "A", modified: "M", deleted: "D", renamed: "R", conflict: "!" } as const;

function GroupCheckbox({ label, picked, total, disabled, onToggle }: { label: string; picked: number; total: number; disabled: boolean; onToggle: (checked: boolean) => void }) {
  const input = useRef<HTMLInputElement>(null);
  const mixed = picked > 0 && picked < total;
  useEffect(() => {
    if (input.current !== null) input.current.indeterminate = mixed;
  }, [mixed]);
  return <input ref={input} type="checkbox" aria-label={label} checked={total > 0 && picked === total} disabled={disabled || total === 0} onChange={(event) => onToggle(event.target.checked)} />;
}

export interface GitFileListProps {
  rows: readonly GitRow[];
  picked: ReadonlySet<string>;
  current: string | undefined;
  counts: ReadonlyMap<string, LineCount | null>;
  /** 提交进行中不能改动选择 */
  locked: boolean;
  ja: boolean;
  onSelect: (key: string) => void;
  onPick: (rows: readonly GitRow[], checked: boolean) => void;
}

export function GitFileList({ rows, picked, current, counts, locked, ja, onSelect, onPick }: GitFileListProps) {
  const t = (zh: string, jp: string) => (ja ? jp : zh);
  const groupLabel = { conflict: t("冲突", "競合"), staged: t("已暂存", "ステージ済み"), unstaged: t("未暂存", "未ステージ") };
  return (
    <div className="task-review__files">
      <div className="task-review__list git-list">
        {GIT_GROUPS.map((group) => {
          const members = rows.filter((row) => row.group === group);
          if (members.length === 0) return null;
          const pickable = members.filter(canPick);
          return (
            <section key={group} className="git-group" data-group={group} aria-label={groupLabel[group]}>
              <header className="git-group__head">
                {group === "conflict" ? null : (
                  <GroupCheckbox
                    label={t(`选择全部${groupLabel[group]}的文件`, `${groupLabel[group]}のファイルをすべて選択`)}
                    picked={pickable.filter((row) => picked.has(row.key)).length}
                    total={pickable.length}
                    disabled={locked}
                    onToggle={(checked) => onPick(pickable, checked)}
                  />
                )}
                <span>{groupLabel[group]}</span>
                <span className="git-group__count">{members.length}</span>
              </header>
              {members.map((row) => {
                const split = row.path.replace(/\/$/u, "").lastIndexOf("/") + 1;
                const change = describeChange(row.change, ja);
                const secret = row.change === "untracked" && looksSecret(row.path);
                const directory = row.originalPath === undefined ? row.path.slice(0, Math.max(0, split - 1)) : `← ${row.originalPath}`;
                return (
                  <div key={row.key} className="git-file" data-change={row.change} data-current={row.key === current ? "true" : undefined}>
                    {group === "conflict" ? null : (
                      <input
                        type="checkbox"
                        aria-label={t(`提交 ${row.path}`, `${row.path} をコミットに含める`)}
                        checked={picked.has(row.key)}
                        disabled={locked || !canPick(row)}
                        onChange={(event) => onPick([row], event.target.checked)}
                      />
                    )}
                    <button
                      type="button"
                      aria-current={row.key === current ? "true" : undefined}
                      aria-label={t(`${row.path}，${change}`, `${row.path}、${change}`)}
                      title={secret ? t(`${row.path}\n文件名像是存有密钥，默认不提交`, `${row.path}\n秘密情報を含む可能性があるため、既定ではコミットしません`) : row.path}
                      onClick={() => onSelect(row.key)}
                    >
                      <span className="review-file__badge">{BADGE[row.change]}</span>
                      <span className="git-file__name">{row.path.slice(split)}</span>
                      <span className="git-file__directory">{secret ? t("可能含密钥", "秘密情報の可能性") : directory}</span>
                      <span className="git-file__count"><LineCounts count={counts.get(row.key) ?? undefined} ja={ja} /></span>
                    </button>
                  </div>
                );
              })}
            </section>
          );
        })}
      </div>
    </div>
  );
}
