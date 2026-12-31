import type { RunFileChange } from "../../services/desktop-bridge";

export function runChangeStateLabel(change: Pick<RunFileChange, "state" | "agent" | "current">, ja: boolean): string {
  switch (change.state) {
    case "agent":
      return ja ? "未処理" : "待处理";
    case "reviewed":
      // 处理后的内容与运行写入的版本不同，说明只撤销了其中一部分
      if (change.agent.digest !== change.current.digest) return ja ? "一部取り消し" : "部分撤销";
      return ja ? "保持済み" : "已保留";
    case "reverted":
      return ja ? "取り消し済み" : "已撤销";
    case "conflict":
      return ja ? "競合" : "冲突";
  }
}
