export interface CCChanSettings {
  /** 没有 Bot（或 Bot 没选形象）时用的角色。 */
  defaultPetId: string;
  autoStart: boolean;
  windowVisible: boolean;
  /** 物理像素桌面坐标（windowPosPhysical=false 时是旧版本的逻辑像素）。 */
  windowX: number | null;
  windowY: number | null;
  windowPosPhysical: boolean;
  petSize: number;
  /** 桌宠当前代表的 Bot；缺省 / 已删除 = 第一个 Bot，没有 Bot 时用 cc酱。 */
  activeBotId?: string | null;
  /** 外观：桌宠 / 任务球（缺省 = 桌宠）。 */
  appearance: CCChanAppearance;
  /** 任务球列表排序。 */
  orbSort: CCChanOrbSort;
  /** 任务球列表「悬停即切换」。 */
  orbHoverSwitch: boolean;
}

export type CCChanAppearance = "pet" | "orb";
export type CCChanOrbSort = "recent" | "attention";

export interface PetAnimationSpec {
  row: number;
  frames: number;
  fps: number;
  colOffset?: number;
}

export interface PetMeta {
  id: string;
  displayName: string;
  description: string;
  spritesheetUrl: string;
  atlas: { cellW: number; cellH: number; cols: number; rows: number };
  animations: Record<string, PetAnimationSpec>;
  /** 像素风精灵：缩放用最近邻（pixelated）；缺省为插画风平滑缩放。 */
  pixelArt?: boolean;
  /** builtin / user / codex（只读的 ~/.codex/pets）。 */
  source?: string;
}

export interface CCChanEvent {
  kind: "task-complete" | "task-failed" | "task-waiting";
  sessionId: string;
  ok: boolean;
  ts: number;
}

/** 主窗口推给宠物窗口的会话目录：会话名 + 用户是否正在看它。 */
export interface SessionDirectoryEntry {
  sessionId: string;
  /** 与侧栏会话卡同一规则的单行标题（重命名 > 提炼标题 > 首条提问 > 标签名）。 */
  title: string;
  /** 项目显示名（旧版主窗口不推，可缺省）。 */
  projectName?: string | null;
  /** CLI 显示名：Claude / Codex …（旧版主窗口不推，可缺省）。 */
  cli?: string | null;
  /** 主窗口聚焦且该会话所在标签可见。 */
  viewed: boolean;
  /** 最后一次真实键盘输入（主窗口 useTerminalInputActivityStore）；切换会话不算。 */
  lastInputAt?: number | null;
  /** 主窗口当前激活面板里的那个会话（任务球「当前」，不进列表）。 */
  active?: boolean;
  /** 会话在主窗口某个布局的终端标签里（通知卡片窗口据此决定是否给「弹出终端」）。 */
  inLayout?: boolean;
  /** 会话所在布局名（通知卡片窗口「去布局」提示用；不在布局时缺省）。 */
  layoutName?: string | null;
  /** 会话所在窗格在该布局里的 1 起序号（同上）。 */
  paneIndex?: number | null;
  /** 该会话最后一次用户输入（≤300 字符；通知卡片「你的输入」用）。拿不到时缺省。 */
  lastPrompt?: string | null;
  /** 这句输入归属的时刻（与 lastPrompt 配套；缺省 = 来源不明，卡片不采用）。 */
  lastPromptAt?: number | null;
  /** 该会话最近一轮的开始时刻（卡片没有耗时信息时用来判断输入属于哪一轮）。 */
  turnStartedAt?: number | null;
}

export interface SessionDirectoryPayload {
  sessions: SessionDirectoryEntry[];
}
