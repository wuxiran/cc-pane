// 暂存的草稿：所有对话共用一份，存 localStorage，重启和关闭标签都还在。
// 大图片超出 localStorage 配额，只留在内存里；落盘的那份记下缺了哪些图。
import { create } from "zustand";
import type { AgentChatAttachment } from "@/types/agentChat";
import type { BotMention } from "./useBotAskStore";
import { handleErrorSilent } from "@/utils/errorHandler";

export interface StashedDraft {
  id: string;
  at: number;
  text: string;
  attachments: AgentChatAttachment[];
  /** 草稿里 `@Bot` 的结构化提及；丢了的话恢复后会被当成文件引用发给当前会话。 */
  mentions: BotMention[];
  missingImages?: string[];
}

export const DRAFT_STASH_KEY = "cc-panes-agent-chat-draft-stash";
/** localStorage 由全部 store 共用（一般约 500 万字符），暂存只占其中一部分。图片另算，是所有暂存合计。 */
const MAX_PERSISTED_IMAGE_CHARS = 1_000_000;
const MAX_PERSISTED_CHARS = 2_000_000;
export const MAX_STASHED_DRAFTS = 50;

/** 落盘时去掉了图片的草稿，这里留着完整的。 */
const fullCopies = new Map<string, StashedDraft>();
/** 根本没能落盘的草稿。 */
const unsaved = new Map<string, StashedDraft>();

function isStashedDraft(value: unknown): value is StashedDraft {
  const draft = value as Partial<StashedDraft> | null;
  return typeof draft === "object" && draft !== null && typeof draft.id === "string" && typeof draft.at === "number"
    && typeof draft.text === "string" && Array.isArray(draft.attachments) && Array.isArray(draft.mentions);
}

function readPersisted(): StashedDraft[] {
  try {
    const parsed: unknown = JSON.parse(localStorage.getItem(DRAFT_STASH_KEY) ?? "[]");
    return Array.isArray(parsed) ? parsed.filter(isStashedDraft) : [];
  } catch (error) {
    handleErrorSilent(error, "read chat draft stash");
    return [];
  }
}

function writePersisted(entries: StashedDraft[]): boolean {
  try {
    localStorage.setItem(DRAFT_STASH_KEY, JSON.stringify(entries));
    return true;
  } catch (error) {
    handleErrorSilent(error, "save chat draft stash");
    return false;
  }
}

const loadEntries = (): StashedDraft[] =>
  [...readPersisted().map((entry) => fullCopies.get(entry.id) ?? entry), ...unsaved.values()].sort((a, b) => a.at - b.at);

const imageChars = (entry: StashedDraft) => entry.attachments.reduce((sum, attachment) => sum + attachment.data.length, 0);

function trimImages(entry: StashedDraft, persisted: readonly StashedDraft[]): StashedDraft {
  const size = imageChars(entry);
  if (size === 0 || size + persisted.reduce((sum, other) => sum + imageChars(other), 0) <= MAX_PERSISTED_IMAGE_CHARS) return entry;
  const inline = entry.attachments.filter((attachment) => attachment.data);
  return {
    ...entry,
    attachments: entry.attachments.filter((attachment) => !attachment.data),
    missingImages: [...(entry.missingImages ?? []), ...inline.map((attachment) => attachment.name)],
  };
}

/** full：没有收下，草稿必须留在原处。 */
export type StashDurability = "saved" | "images-in-memory" | "memory-only" | "full";

interface ChatDraftStashStore {
  /** 旧的在前，最新的在最后。 */
  entries: StashedDraft[];
  add: (draft: Pick<StashedDraft, "text" | "attachments" | "mentions">) => StashDurability;
  /** 取出并移除；已经被另一个窗口取走时返回 null。 */
  take: (id: string) => StashedDraft | null;
  reload: () => void;
}

export const useChatDraftStashStore = create<ChatDraftStashStore>((set) => ({
  entries: loadEntries(),
  add: (draft) => {
    const entry: StashedDraft = { ...draft, id: crypto.randomUUID(), at: Date.now() };
    // 先重新读一遍：别的窗口可能也暂存过，不能拿旧列表盖掉。
    const persisted = readPersisted();
    const trimmed = trimImages(entry, persisted);
    const next = [...persisted, trimmed];
    if (next.length + unsaved.size > MAX_STASHED_DRAFTS || JSON.stringify(next).length > MAX_PERSISTED_CHARS) return "full";
    const saved = writePersisted(next);
    if (!saved) unsaved.set(entry.id, entry);
    else if (trimmed !== entry) fullCopies.set(entry.id, entry);
    set({ entries: loadEntries() });
    return !saved ? "memory-only" : trimmed === entry ? "saved" : "images-in-memory";
  },
  take: (id) => {
    const entry = loadEntries().find((candidate) => candidate.id === id) ?? null;
    if (entry && !unsaved.delete(id)) writePersisted(readPersisted().filter((candidate) => candidate.id !== id));
    fullCopies.delete(id);
    set({ entries: loadEntries() });
    return entry;
  },
  reload: () => set({ entries: loadEntries() }),
}));

if (typeof window !== "undefined") {
  window.addEventListener("storage", (event) => {
    if (event.key === DRAFT_STASH_KEY || event.key === null) useChatDraftStashStore.getState().reload();
  });
}
