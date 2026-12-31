import i18n from "@/i18n";
import "@/stores";
import { act, renderHook } from "@testing-library/react";
import { useState } from "react";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { usePendingDraft } from "@/components/agentchat/pendingDraft";
import { terminalService } from "@/services/terminalService";
import { dropAgentChatDraft, useAgentChatDraftStore } from "@/stores/useAgentChatDraftStore";
import type { Tab } from "@/types";
import { canReferenceTerminal, insertTerminalReference, safeReferenceTitle, terminalReferenceError, terminalReferenceText } from "./terminalReference";

const tab = (id: string, overrides: Partial<Tab> = {}): Tab => ({
  id, title: id, contentType: "terminal", projectId: "", projectPath: "/p", sessionId: `s-${id}`, cliTool: "none", ...overrides,
});
const shell = tab("shell");
const claude = tab("claude", { cliTool: "claude" });
const chat = tab("chat", { contentType: "agent-chat", sessionId: null });

beforeEach(async () => {
  await i18n.changeLanguage("en");
  vi.restoreAllMocks();
  dropAgentChatDraft("chat");
});

describe("canReferenceTerminal", () => {
  it("accepts live terminals onto agent chats and running CLIs only", () => {
    expect(canReferenceTerminal(shell, chat)).toBe(true);
    expect(canReferenceTerminal(shell, claude)).toBe(true);
    expect(canReferenceTerminal(claude, chat)).toBe(true);
    expect(canReferenceTerminal(claude, shell)).toBe(false);
    expect(canReferenceTerminal(claude, claude)).toBe(false);
    expect(canReferenceTerminal(chat, claude)).toBe(false);
    expect(canReferenceTerminal(tab("dead", { sessionId: null }), chat)).toBe(false);
    expect(canReferenceTerminal(shell, tab("dead", { cliTool: "claude", sessionId: null }))).toBe(false);
  });

  it("uses the active split of a terminal tab", () => {
    const split = tab("split", {
      activeTerminalPaneId: "b",
      terminalRootPane: { type: "split", id: "r", direction: "horizontal", sizes: [50, 50], children: [
        { type: "leaf", id: "a", sessionId: "s-a", cliTool: "none" },
        { type: "leaf", id: "b", sessionId: "s-b", cliTool: "claude" },
      ] },
    });
    expect(canReferenceTerminal(shell, split)).toBe(true);
    expect(terminalReferenceText(split)).toContain("sessionId=s-b");
  });
});

describe("reference text", () => {
  it("never carries line breaks or control characters from the tab title", () => {
    expect(safeReferenceTitle("a\r\nrm -rf\u001b[31m\u0007 b\u2028c")).toBe("a rm -rf 31m b c");
    expect(safeReferenceTitle("x".repeat(80))).toHaveLength(61);
    const text = terminalReferenceText(tab("t", { title: "x\ry\n<b>" }))!;
    expect(text).not.toMatch(/[\r\n\u001b]/);
    expect(text).toContain('"x y <b>"');
  });

  it("points to the right tool for shells and agent sessions", () => {
    expect(terminalReferenceText(shell)).toContain("submit_to_session");
    // sessionId 会随恢复换新，标签 id 不会
    expect(terminalReferenceText(shell)).toContain("tabId=shell");
    expect(terminalReferenceText(claude)).toContain("message_tab");
    expect(terminalReferenceText(claude)).toContain("tabId=claude");
  });
});

describe("insertTerminalReference", () => {
  it("types into a CLI without submitting", async () => {
    const paste = vi.spyOn(terminalService, "paste").mockResolvedValue();
    expect(await insertTerminalReference(shell, claude)).toBe(true);
    expect(paste).toHaveBeenCalledWith("s-claude", expect.stringMatching(/^\[.*sessionId=s-shell.*\] $/));
  });

  it("does not report success when the CLI is waiting for an answer", async () => {
    const refusal = { code: "TERMINAL_AWAITING_ANSWER", message: "raw" };
    vi.spyOn(terminalService, "paste").mockRejectedValue(refusal);
    await expect(insertTerminalReference(shell, claude)).rejects.toBe(refusal);
    // 桌面（结构化）与网页端（纯文本）两种错误都要翻译出来
    for (const error of [refusal, new Error("[TERMINAL_AWAITING_ANSWER] raw")]) {
      expect(terminalReferenceError(error)).toMatch(/waiting for your answer/);
    }
    expect(terminalReferenceError(new Error("boom"))).toBe("boom");
  });

  it("appends to the draft of a running chat", async () => {
    await insertTerminalReference(shell, chat);
    await insertTerminalReference(claude, chat);
    const text = useAgentChatDraftStore.getState().drafts.chat.text;
    expect(text).toContain("s-shell");
    expect(text).toContain("s-claude");
  });

  it("appends to the start page draft without replacing what was typed", async () => {
    const { result, unmount } = renderHook(() => {
      const [draft, setDraft] = useState("look at");
      usePendingDraft("chat", setDraft, { current: null });
      return draft;
    });
    await act(async () => { await insertTerminalReference(shell, chat); });
    expect(result.current).toMatch(/^look at \[.*s-shell/);
    expect(useAgentChatDraftStore.getState().drafts.chat).toBeUndefined();
    unmount();
    await insertTerminalReference(shell, chat);
    expect(useAgentChatDraftStore.getState().drafts.chat.text).toContain("s-shell");
  });
});
