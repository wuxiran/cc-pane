/** 画布快捷键（docs/118 §7.1）：工具条提示、快捷键说明浮层、键盘处理共用一份。 */
export const MOD_KEY = typeof navigator !== "undefined" && /Mac/i.test(navigator.platform) ? "⌘" : "Ctrl+";

import type workbenchZh from "@/i18n/locales/zh-CN/workbench.json";

export type ShortcutId = keyof (typeof workbenchZh)["shortcuts"];
/** 画布历史一步的说明（workbench:history.<key>） */
export type HistoryLabelKey = keyof (typeof workbenchZh)["history"];

export interface ShortcutItem {
  keys: string;
  id: ShortcutId;
}

export const CANVAS_SHORTCUTS: ShortcutItem[] = [
  { keys: "N", id: "newTask" },
  { keys: "0", id: "fit" },
  { keys: "V", id: "select" },
  { keys: "H", id: "hand" },
  { keys: `${MOD_KEY}Z`, id: "undo" },
  { keys: `${MOD_KEY}⇧Z`, id: "redo" },
  { keys: `${MOD_KEY}A`, id: "selectAll" },
  { keys: `${MOD_KEY}G`, id: "group" },
  { keys: `${MOD_KEY}⇧G`, id: "ungroup" },
  { keys: "M", id: "minimap" },
  { keys: "?", id: "help" },
  { keys: "Esc", id: "escape" },
];
