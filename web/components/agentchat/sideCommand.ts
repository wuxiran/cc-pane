// `/side <问题>`（别名 `/btw`）：只认消息开头的第一个词。
import "@/i18n/sideChatResources";
import i18n from "@/i18n";
import type { ComposerSuggestion } from "./useComposerSuggestions";

const SIDE_RE = /^\/(?:side|btw)(?=\s|$)([\s\S]*)$/i;

/** 问题正文；不是侧边对话命令时返回 null。 */
export function parseSideCommand(text: string): string | null {
  return SIDE_RE.exec(text.trim())?.[1].trim() ?? null;
}

export const isSideCommand = (text: string): boolean => parseSideCommand(text) !== null;

export function sideSuggestions(query: string): ComposerSuggestion[] {
  return ["side", "btw"].filter((name) => name.startsWith(query)).map((name) => ({
    key: `side:${name}`,
    kind: "command",
    label: `/${name}`,
    detail: i18n.t("commandHint", { ns: "sideChat" }),
    nextDraft: `/${name} `,
  }));
}
