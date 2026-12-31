// 输入框的草稿暂存与长文本粘贴。
import "@/i18n";
import { act, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { invoke } from "@tauri-apps/api/core";
import { readText } from "@tauri-apps/plugin-clipboard-manager";
import { TooltipProvider } from "@/components/ui/tooltip";
import { acquireChatDraft, useAgentChatDraftStore } from "@/stores/useAgentChatDraftStore";
import { useAgentChatRemoteStore, type AgentChatRemoteTarget } from "@/stores/useAgentChatRemoteStore";
import { useAgentChatStore } from "@/stores/useAgentChatStore";
import { useBotAskStore } from "@/stores/useBotAskStore";
import { DRAFT_STASH_KEY, MAX_STASHED_DRAFTS, useChatDraftStashStore } from "@/stores/useChatDraftStashStore";
import ChatComposer from "./ChatComposer";

vi.mock("@/services/runtime", async (importOriginal) => ({ ...(await importOriginal<object>()), isTauriRuntime: () => true }));
vi.mock("@tauri-apps/plugin-clipboard-manager", () => ({ readText: vi.fn().mockResolvedValue(""), writeText: vi.fn() }));
vi.mock("@/utils/errorHandler", async (importOriginal) => ({ ...(await importOriginal<object>()), handleErrorSilent: vi.fn() }));

const CHAT = "stash-chat";
const LONG = "行".repeat(11_000);
let saveText: () => Promise<unknown>;

const draft = () => useAgentChatDraftStore.getState().drafts[CHAT];
const entries = () => useChatDraftStashStore.getState().entries;
const notices = () => useAgentChatStore.getState().chats[CHAT].items.flatMap((item) => item.type === "notice" ? [item.text] : []);
const composer = () => screen.getByRole<HTMLTextAreaElement>("textbox");
const cmdS = (extra = {}) => fireEvent.keyDown(composer(), { key: "s", metaKey: true, ...extra });
const type = (value: string) => fireEvent.change(composer(), { target: { value } });
const attach = (attachment: { name: string; path?: string; data?: string }) => act(() =>
  useAgentChatDraftStore.getState().addAttachments(CHAT, acquireChatDraft(CHAT), [
    { mimeType: attachment.data ? "image/png" : "", data: "", kind: attachment.data ? "image" : "file", ...attachment },
  ]));
const paste = (text: string) => act(async () => {
  fireEvent.paste(composer(), { clipboardData: { items: [], files: [], getData: () => text } });
});

beforeEach(() => {
  vi.clearAllMocks();
  Object.defineProperty(navigator, "platform", { configurable: true, value: "MacIntel" });
  entries().forEach((entry) => useChatDraftStashStore.getState().take(entry.id));
  localStorage.removeItem(DRAFT_STASH_KEY);
  useAgentChatStore.getState().dropChat(CHAT);
  useAgentChatStore.getState().setSnapshot(CHAT, { chatId: CHAT, engineId: "claude", phase: "ready" });
  useAgentChatRemoteStore.getState().setTarget(CHAT, null);
  useBotAskStore.getState().clearMentions(CHAT);
  saveText = () => Promise.resolve("/shots/pasted_1.txt");
  vi.mocked(invoke).mockImplementation(((command: string) => {
    if (command === "read_clipboard_file_paths") return Promise.resolve([]);
    if (command === "screenshot_save_text_attachment") return saveText();
    return Promise.resolve(null);
  }) as typeof invoke);
  render(<TooltipProvider><ChatComposer chatId={CHAT} cwd="/proj" phase="ready" generating={false} availableCommands={[]} /></TooltipProvider>);
});

describe("draft stash", () => {
  it("stashes text, attachments and mentions, and brings back the newest", () => {
    act(() => useBotAskStore.getState().addMention(CHAT, { kind: "bot", id: "b", name: "Helper", token: "Helper" } as never));
    type("first");
    attach({ name: "a.md", path: "/a.md" });
    expect(cmdS()).toBe(false);
    expect(draft()).toMatchObject({ text: "", attachments: [] });
    expect(useBotAskStore.getState().mentions[CHAT]).toBeUndefined();
    type("second");
    cmdS();
    expect(screen.getByRole("button", { name: "暂存的草稿：2" })).toBeInTheDocument();

    cmdS();
    expect(draft().text).toBe("second");
    type("");
    cmdS();
    expect(draft()).toMatchObject({ text: "first", attachments: [{ name: "a.md", path: "/a.md" }] });
    expect(useBotAskStore.getState().mentions[CHAT]).toHaveLength(1);
    expect(entries()).toEqual([]);
  });

  it("does not bounce the draft back while the key is held", () => {
    type("keep");
    cmdS();
    cmdS({ repeat: true });
    expect(draft().text).toBe("");
    expect(entries()).toHaveLength(1);
  });

  it("never overwrites a draft from the list, and can delete an entry", () => {
    type("old");
    cmdS();
    type("current");
    fireEvent.click(screen.getByRole("button", { name: "暂存的草稿：1" }));
    const row = screen.getByRole("button", { name: /恢复草稿/ });
    expect(row).toBeDisabled();
    type("");
    fireEvent.click(row);
    expect(draft().text).toBe("old");
    cmdS();
    fireEvent.click(screen.getByRole("button", { name: "暂存的草稿：1" }));
    fireEvent.click(screen.getByRole("button", { name: "删除暂存的草稿" }));
    expect(entries()).toEqual([]);
    expect(draft().text).toBe("");
  });

  it("survives a restart, and says which large images did not", async () => {
    type("text");
    attach({ name: "big.png", data: "x".repeat(1_000_001) });
    cmdS();
    expect(notices().join()).toContain("只保留到应用关闭");
    expect(entries()[0].attachments).toHaveLength(1);

    vi.resetModules();
    const fresh = (await import("@/stores/useChatDraftStashStore")).useChatDraftStashStore;
    expect(fresh.getState().entries).toMatchObject([{ text: "text", attachments: [], missingImages: ["big.png"] }]);
  });

  it("keeps the draft in memory when storage is full", () => {
    const setItem = vi.spyOn(Object.getPrototypeOf(localStorage) as Storage, "setItem").mockImplementation(() => { throw new Error("quota"); });
    const own = Object.getOwnPropertyDescriptor(localStorage, "setItem");
    if (own) Object.defineProperty(localStorage, "setItem", { configurable: true, value: () => { throw new Error("quota"); } });
    try {
      type("precious");
      cmdS();
      expect(notices().join()).toContain("没能存到磁盘");
      cmdS();
      expect(draft().text).toBe("precious");
    } finally {
      setItem.mockRestore();
      if (own) Object.defineProperty(localStorage, "setItem", own);
    }
  });

  it("keeps the draft in the input when the stash is full", () => {
    for (let index = 0; index < MAX_STASHED_DRAFTS; index++) {
      act(() => { useChatDraftStashStore.getState().add({ text: `d${index}`, attachments: [], mentions: [] }); });
    }
    type("one more");
    cmdS();
    expect(draft().text).toBe("one more");
    expect(entries()).toHaveLength(MAX_STASHED_DRAFTS);
    expect(notices().join()).toContain("暂存已满");
  });

  it("shares one image budget and one size limit between all stashed drafts", () => {
    const add = (text: string, data = "") => useChatDraftStashStore.getState().add({
      text, mentions: [], attachments: data ? [{ name: "a.png", mimeType: "image/png", data, kind: "image" }] : [],
    });
    act(() => {
      expect(add("a", "x".repeat(600_000))).toBe("saved");
      expect(add("b", "x".repeat(600_000))).toBe("images-in-memory");
      expect(add("c")).toBe("saved");
      expect(add("x".repeat(1_500_000))).toBe("full");
    });
    expect(entries().map((entry) => entry.text)).toEqual(["a", "b", "c"]);
    expect(entries()[1].attachments).toHaveLength(1);
    expect(localStorage.getItem(DRAFT_STASH_KEY)!.length).toBeLessThan(2_000_000);
  });

  it("warns when a stashed file has since been cleaned up", async () => {
    type("see file");
    attach({ name: "pasted_1.txt", path: "/shots/pasted_1.txt" });
    cmdS();
    vi.mocked(invoke).mockRejectedValue(new Error("not found"));
    cmdS();
    await waitFor(() => expect(notices().join()).toContain("pasted_1.txt"));
    expect(draft().text).toBe("see file");
  });
});

describe("long paste", () => {
  it("turns 32 KiB of UTF-8 into a file and leaves shorter text inline", async () => {
    await paste("x".repeat(32 * 1024 - 1));
    expect(composer().value).toHaveLength(32 * 1024 - 1);
    type("");
    await paste(LONG);
    expect(await screen.findByText("pasted_1.txt")).toBeInTheDocument();
    expect(invoke).toHaveBeenCalledWith("screenshot_save_text_attachment", { text: LONG });
    expect(composer().value).toBe("");
  });

  it("inserts the text inline when saving fails, after what was typed meanwhile", async () => {
    let fail: (error: Error) => void = () => {};
    saveText = () => new Promise((_, reject) => { fail = reject; });
    await paste(LONG);
    type("typed ");
    await act(async () => fail(new Error("disk full")));
    expect(composer().value).toBe(`typed ${LONG}`);
    expect(draft().attachments).toEqual([]);
  });

  it("pastes inline in remote chats", async () => {
    act(() => useAgentChatRemoteStore.getState().setTarget(CHAT, { machineId: "m" } as AgentChatRemoteTarget));
    await paste(LONG);
    expect(composer().value).toBe(LONG);
  });

  it("⌘⇧V pastes long text inline", async () => {
    vi.mocked(readText).mockResolvedValueOnce(LONG);
    await act(async () => { fireEvent.keyDown(composer(), { key: "V", metaKey: true, shiftKey: true }); });
    expect(composer().value).toBe(LONG);
    expect(invoke).not.toHaveBeenCalledWith("screenshot_save_text_attachment", expect.anything());
  });
});
