import "@/i18n";
import { act, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { TooltipProvider } from "@/components/ui/tooltip";
import i18n from "@/i18n";
import { agentChatService } from "@/services/agentChatService";
import { ensureAgentChatListener } from "@/stores/agentChatEvents";
import { useAgentChatStore } from "@/stores/useAgentChatStore";
import { useChatLimitStore } from "@/stores/useChatLimitStore";
import { useChatQueueStore } from "@/stores/useChatQueueStore";
import type { AcpChatEvent, AcpChatSnapshot } from "@/types/agentChat";
import ChatLimitBanner, { formatResetTime } from "./ChatLimitBanner";

const bridge = vi.hoisted(() => ({ dispatch: null as null | ((event: unknown) => void) }));
vi.mock("@/services/agentChatService", () => ({
  agentChatService: {
    prompt: vi.fn(), steer: vi.fn(), cancel: vi.fn(), goal: vi.fn(),
    listen: vi.fn((handler: (event: unknown) => void) => { bridge.dispatch = handler; return Promise.resolve(); }),
  },
}));
vi.mock("@/stores/agentChatTranscript", () => ({ applyRestoredTranscript: vi.fn(), persistAgentChatTranscript: vi.fn() }));
vi.mock("@/utils/errorHandler", async (importOriginal) => ({
  ...(await importOriginal<object>()),
  handleErrorSilent: vi.fn(),
}));

const CHAT = "tab-limit-test";
const HOUR = 3_600_000;
const START = new Date("2026-12-30T10:00:00").getTime();
const prompt = vi.mocked(agentChatService.prompt);

const emit = (kind: string, payload: unknown) =>
  bridge.dispatch!({ chatId: CHAT, kind, payload } as AcpChatEvent);
const state = (patch: Partial<AcpChatSnapshot> = {}) => act(() => emit("state", {
  chatId: CHAT, engineId: "claude", phase: "ready", acpSessionId: "s1", autoApproveKinds: [], ...patch,
}));
const endTurn = async (payload: object = { stopReason: "end_turn" }) => {
  await act(async () => { emit("turn_ended", payload); });
  await state();
};
const hitLimit = (resetsAt: number | null) => endTurn({ stopReason: "error", error: "limit", usageLimit: { resetsAt } });
const elapse = (ms: number) => act(async () => { await vi.advanceTimersByTimeAsync(ms); });
const limit = () => useChatLimitStore.getState().limits[CHAT];
const button = (name: string) => screen.queryByRole("button", { name });
const show = () => render(<TooltipProvider><ChatLimitBanner chatId={CHAT} /></TooltipProvider>);
const enqueue = (text: string) =>
  useChatQueueStore.getState().enqueue(CHAT, { text, promptBlocks: [{ type: "text", text }] });
const sent = () => prompt.mock.calls.map(([, blocks]) => (blocks[0] as { text: string }).text);
/** 用户开启自动继续，横幅随即卸载（标签切走）。 */
const arm = () => {
  const view = show();
  fireEvent.click(button("Resume at reset")!);
  view.unmount();
};

beforeEach(async () => {
  vi.useFakeTimers();
  vi.setSystemTime(START);
  vi.clearAllMocks();
  prompt.mockResolvedValue(undefined);
  await i18n.changeLanguage("en");
  ensureAgentChatListener();
  await act(async () => { useAgentChatStore.getState().dropChat(CHAT); });
  await state();
  await state({ phase: "generating" });
});
afterEach(() => { vi.useRealTimers(); });

describe("usage limit banner", () => {
  it("does nothing on its own when a limit is hit", async () => {
    await hitLimit(START + HOUR);
    show();
    expect(screen.getByTestId("chat-limit-banner").textContent).toContain(formatResetTime(START + HOUR, START, "en"));
    expect(screen.getByTestId("chat-limit-banner").textContent).toContain("keep CC-Panes open");
    expect(button("Continue")).toBeNull();
    await elapse(3 * HOUR);
    expect(prompt).not.toHaveBeenCalled();
    expect(button("Continue")).not.toBeNull();
  });

  it("offers only a manual continue without a usable reset time", async () => {
    await hitLimit(START - HOUR);
    show();
    expect(limit().resetsAt).toBeNull();
    expect(button("Resume at reset")).toBeNull();
    await act(async () => { fireEvent.click(button("Continue")!); });
    expect(sent()).toEqual([expect.stringContaining("check whether it already took effect")]);
    expect(screen.queryByTestId("chat-limit-banner")).toBeNull();
  });

  it("ignores failures the backend did not identify as a usage limit", async () => {
    await endTurn({ stopReason: "error", error: "429 You've hit your limit" });
    expect(limit()).toBeUndefined();
  });

  it("shows the date when the reset is on another day", () => {
    expect(formatResetTime(START + 48 * HOUR, START, "en")).toMatch(/Jan 1/);
    expect(formatResetTime(START + HOUR, START, "en")).not.toMatch(/Dec/);
  });
});

describe("resume at reset", () => {
  it("sends one continue message after the reset and then drains the queue", async () => {
    enqueue("queued");
    await hitLimit(START + HOUR);
    expect(useChatQueueStore.getState().queues[CHAT].paused).toBe(true);
    arm();
    await elapse(HOUR);
    expect(prompt).not.toHaveBeenCalled();
    await elapse(60_000);
    expect(prompt).toHaveBeenCalledTimes(1);
    await elapse(5 * HOUR);
    expect(prompt).toHaveBeenCalledTimes(1);
    await endTurn();
    expect(sent()[1]).toBe("queued");
    expect(limit()).toBeUndefined();
  });

  it("resumes a goal that the limit stopped instead of sending one ordinary message", async () => {
    vi.mocked(agentChatService.goal).mockResolvedValue("started");
    await hitLimit(START + HOUR);
    await state({
      goal: { objective: "ship it", status: "usageLimited" },
      goalActions: ["set", "clear", "pause", "resume"],
    });
    arm();
    await elapse(HOUR + 60_000);
    expect(agentChatService.goal).toHaveBeenCalledExactlyOnceWith(CHAT, { action: "resume" });
    expect(prompt).not.toHaveBeenCalled();
  });

  it("keeps a queue the user had paused, and holds back a message waiting to be steered", async () => {
    enqueue("mine");
    useChatQueueStore.getState().pause(CHAT);
    await hitLimit(START + HOUR);
    expect(limit().resumeQueue).toBe(false);
    await state({ phase: "generating" });
    useChatQueueStore.getState().resume(CHAT);
    useChatQueueStore.getState().promote(CHAT, useChatQueueStore.getState().queues[CHAT].messages[0].id, "next");
    await hitLimit(START + HOUR);
    expect(prompt).not.toHaveBeenCalled();
    expect(useChatQueueStore.getState().queues[CHAT].messages).toHaveLength(1);
  });

  it("goes by the wall clock after sleep, even for resets weeks away", async () => {
    await hitLimit(START + 30 * 24 * HOUR);
    arm();
    await elapse(HOUR);
    expect(prompt).not.toHaveBeenCalled();
    vi.setSystemTime(START + 31 * 24 * HOUR);
    await elapse(15_000);
    expect(prompt).toHaveBeenCalledTimes(1);
  });

  it("can be cancelled", async () => {
    await hitLimit(START + HOUR);
    show();
    fireEvent.click(button("Resume at reset")!);
    fireEvent.click(button("Cancel")!);
    await elapse(2 * HOUR);
    expect(prompt).not.toHaveBeenCalled();
  });

  it.each([
    ["the user sends a message", () => {
      act(() => { useAgentChatStore.getState().beginPrompt(CHAT, { text: "hi", promptBlocks: [{ type: "text", text: "hi" }] }); });
    }],
    ["another device starts a turn", () => state({ phase: "generating" })],
    ["the engine is switched", () => state({ phase: "starting", engineId: "codex", acpSessionId: undefined })],
    ["the profile is switched", () => state({ phase: "starting", launchProfileId: "other" })],
    ["another session is opened", () => state({ acpSessionId: "s2" })],
    ["the chat is closed", () => { act(() => useAgentChatStore.getState().dropChat(CHAT)); }],
  ])("is dropped when %s", async (_name, change) => {
    await hitLimit(START + HOUR);
    arm();
    await change();
    expect(limit()).toBeUndefined();
    await elapse(2 * HOUR);
    expect(prompt).not.toHaveBeenCalled();
  });

  it("asks for a restart when the session ends, and stays off afterwards", async () => {
    await hitLimit(START + HOUR);
    arm();
    await state({ phase: "exited" });
    show();
    expect(screen.getByTestId("chat-limit-banner").textContent).toContain("Restart it to continue");
    expect(button("Continue")).toBeNull();
    await state({ phase: "starting" });
    await state();
    await elapse(2 * HOUR);
    expect(prompt).not.toHaveBeenCalled();
    expect(button("Continue")).not.toBeNull();
  });

  it("does not retry when the message could not be sent", async () => {
    enqueue("queued");
    prompt.mockRejectedValue(new Error("offline"));
    await hitLimit(START + HOUR);
    arm();
    await elapse(3 * HOUR);
    expect(prompt).toHaveBeenCalledTimes(1);
    expect(limit().status).toBe("failed");
    expect(useAgentChatStore.getState().chats[CHAT].rejectedPrompt).toBeNull();
    expect(useChatQueueStore.getState().queues[CHAT]).toMatchObject({ paused: true });
    show();
    expect(button("Continue")).not.toBeNull();
  });
});

describe("hitting the limit again", () => {
  it("waits for each later reset, at most three times", async () => {
    await hitLimit(START + HOUR);
    arm();
    for (let round = 1; round <= 3; round += 1) {
      await elapse(HOUR + 60_000);
      expect(prompt).toHaveBeenCalledTimes(round);
      await hitLimit(Date.now() + HOUR);
      expect(limit().status).toBe(round < 3 ? "armed" : "waiting");
    }
    await elapse(5 * HOUR);
    expect(prompt).toHaveBeenCalledTimes(3);
  });

  it.each([["unknown", null], ["not later", START + HOUR]])("stops when the new reset is %s", async (_name, resetsAt) => {
    await hitLimit(START + HOUR);
    arm();
    await elapse(HOUR + 60_000);
    await hitLimit(resetsAt);
    expect(limit().status).toBe("waiting");
    await elapse(5 * HOUR);
    expect(prompt).toHaveBeenCalledTimes(1);
  });

  it("needs a new opt-in after a turn that worked", async () => {
    await hitLimit(START + HOUR);
    arm();
    await elapse(HOUR + 60_000);
    await endTurn();
    await state({ phase: "generating" });
    await hitLimit(Date.now() + HOUR);
    expect(limit().status).toBe("waiting");
  });

  it("does not re-arm after a manual continue", async () => {
    await hitLimit(null);
    show();
    await act(async () => { fireEvent.click(button("Continue")!); });
    await hitLimit(START + HOUR);
    expect(limit().status).toBe("waiting");
  });
});
