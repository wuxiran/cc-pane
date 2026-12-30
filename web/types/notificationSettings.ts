// 通知设置类型（镜像 cc-panes-core/src/models/notification_settings.rs）。

/** 通知送达方式（镜像 cc-panes-core NotificationDelivery） */
export type NotificationDelivery = "system" | "popup" | "both";

/** 任务完成时的动作（镜像 cc-panes-core NotificationCompleteAction） */
export type NotificationCompleteAction = "card" | "popOutTerminal";

/** 通知设置（镜像 cc-panes-core NotificationSettings） */
export interface NotificationSettings {
  enabled: boolean;
  /** 会话退出 / 出错时通知 */
  onExit: boolean;
  onWaitingInput: boolean;
  onlyWhenUnfocused: boolean;
  /** 任务（一轮回复）完成时通知；旧版复用 onWaitingInput */
  onComplete: boolean;
  delivery: NotificationDelivery;
  completeAction: NotificationCompleteAction;
  /** 卡片窗口跟随用户切换桌面 / 屏幕；关 = 只在主窗口所在的桌面出现 */
  popupFollowDesktop: boolean;
}
