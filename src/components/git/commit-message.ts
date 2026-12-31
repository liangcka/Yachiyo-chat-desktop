import type { CommitMaterial } from "../../services/git-client";

/** 常见约定：标题在命令行与各类工具里不换行的长度 */
export const SUBJECT_LIMIT = 72;

export function subjectLength(message: string): number {
  return [...(message.split("\n", 1)[0] ?? "").trimEnd()].length;
}

/** 请求模型撰写提交说明的正文；写作规则在网关的系统提示词里 */
export function commitPrompt(material: CommitMaterial, draft: string, ja: boolean): string {
  const section = (title: string, body: string): string => (body.trim() === "" ? "" : `${title}\n${body.trimEnd()}\n\n`);
  return (
    section(ja ? "リポジトリの最近のコミット件名：" : "仓库最近的提交标题：", material.recent.map((subject) => `- ${subject}`).join("\n")) +
    section(ja ? "ユーザーが書いた下書き（意図を残して整えてください）：" : "用户已写的草稿（保留其意图，在此基础上完善）：", draft) +
    section(ja ? "今回コミットするファイル：" : "本次提交的文件：", material.summary) +
    section(
      material.truncated
        ? ja ? "差分（長いため一部を省略）：" : "差异（过长，省略了一部分）："
        : ja ? "差分：" : "差异：",
      material.diff,
    )
  ).trimEnd();
}

/** 去掉模型偶尔添加的代码块、引导语与多余空行 */
export function cleanCommitMessage(text: string): string {
  const lines = text.replace(/\r\n/gu, "\n").trim().split("\n");
  if (/^```/u.test(lines[0] ?? "")) lines.shift();
  if (/^```\s*$/u.test(lines.at(-1) ?? "")) lines.pop();
  return lines
    .join("\n")
    .replace(/^(?:提交说明|提交信息|コミットメッセージ|commit message)\s*[：:]\s*/iu, "")
    .replace(/\n{3,}/gu, "\n\n")
    .trim();
}
