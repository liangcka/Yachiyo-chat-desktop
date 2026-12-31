import { createContext } from "react";

/** 要审阅的任务改动：运行身份 + 运行实际使用的工作区（可能不是界面当前项目） */
export interface ReviewTarget {
  readonly runId: string;
  readonly workspace: string;
  /** 打开后定位到这个文件 */
  readonly path?: string;
}

/** 打开右侧审阅面板；给出运行时直接审阅该任务的改动，缺省时审阅当前会话最近一次改动文件的任务 */
export const OpenReviewContext = createContext<((target?: ReviewTarget) => void) | undefined>(undefined);

/** 在编辑器中打开项目内的文件并定位；缺省时文件路径按普通文字显示 */
export const OpenFileContext = createContext<((target: { path: string; line?: number; column?: number }) => void) | undefined>(undefined);

/** 打开模型配置页，检查当前服务和密钥。 */
export const OpenModelSettingsContext = createContext<(() => void) | undefined>(undefined);

/** 为当前未绑定项目的任务选择并绑定项目；缺省时只切换界面当前项目 */
export const BindProjectContext = createContext<(() => void) | undefined>(undefined);

/** 只停止某条运行中的命令（按工具调用）；缺省时工具卡不提供停止按钮 */
export const StopCommandContext = createContext<((callId: string) => Promise<boolean>) | undefined>(undefined);

/** 以新消息发送给当前会话（继续任务、重发未送达的补充要求）；缺省时不提供这些入口 */
export const FollowUpContext = createContext<((text: string) => void) | undefined>(undefined);

/** 打开右侧 Artifacts 画布预览的定位目标 */
export interface ArtifactTarget {
  readonly artifactId: string;
  readonly version?: number;
}

/** 打开右侧 Artifacts 画布并定位到指定产物/版本 */
export const OpenArtifactContext = createContext<((target: ArtifactTarget) => void) | undefined>(undefined);
