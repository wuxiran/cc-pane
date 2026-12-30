import "@/i18n";
import i18n from "i18next";
import { act, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { TooltipProvider } from "@/components/ui/tooltip";
import { agentChatService } from "@/services/agentChatService";
import { acquireChatDraft, useAgentChatDraftStore } from "@/stores/useAgentChatDraftStore";
import { useAgentChatStore } from "@/stores/useAgentChatStore";
import { useChatQueueStore } from "@/stores/useChatQueueStore";
import { useSideChatStore } from "@/stores/useSideChatStore";
import type { AcpChatSnapshot } from "@/types/agentChat";
import ChatComposer from "./ChatComposer";
import SideChatBar from "./SideChatBar";
import { startSideChat } from "./sideChat";
import { openSideChatBeside } from "./sideChatPane";
import { startConfiguredChat } from "./startConfiguredChat";

vi.mock("./ChatVoiceButton", () => ({ default: () => null }));
vi.mock("./sideChatPane", () => ({ openSideChatBeside: vi.fn() }));
vi.mock("./startConfiguredChat", () => ({ startConfiguredChat: vi.fn() }));
vi.mock("@/services/agentChatService", () => ({ agentChatService: {
  fork: vi.fn(), get: vi.fn(), stop: vi.fn(), prompt: vi.fn(), steer: vi.fn(), cancel: vi.fn(), renameHistory: vi.fn(),
  saveTranscript: vi.fn(), setConfigOption: vi.fn(), setMode: vi.fn(), setModel: vi.fn(),
} }));

const MAIN = "side-main";
const service = vi.mocked(agentChatService);
const chat = (id: string) => useAgentChatStore.getState().chats[id];
const draft = (id: string) => useAgentChatDraftStore.getState().drafts[id]?.text ?? "";
const childId = () => vi.mocked(openSideChatBeside).mock.calls[0][0].chatId;
const base: AcpChatSnapshot = {
  chatId: MAIN, engineId: "claude", acpSessionId: "main-session", phase: "ready", autoApproveKinds: ["read"],
  agentCapabilities: { sessionCapabilities: { fork: {} } },
};
const setMain = (patch: Partial<AcpChatSnapshot> = {}) => act(() => useAgentChatStore.getState().setSnapshot(MAIN, { ...base, ...patch }));
const composer = (generating = false) => render(<TooltipProvider>
  <ChatComposer chatId={MAIN} cwd="/repo" phase={generating ? "generating" : "ready"} generating={generating} availableCommands={[{ name: "simplify", description: "" }]} />
</TooltipProvider>);
const input = () => screen.getByRole("textbox");
const type = (text: string) => fireEvent.change(input(), { target: { value: text } });
const enter = (init = {}) => fireEvent.keyDown(input(), { key: "Enter", ...init });

beforeEach(async () => {
  await i18n.changeLanguage("en");
  vi.clearAllMocks();
  for (const id of Object.keys(useAgentChatStore.getState().chats)) useAgentChatStore.getState().dropChat(id);
  useSideChatStore.setState({ links: {}, openings: {} });
  setMain();
  useAgentChatStore.getState().addUserMessage(MAIN, "Main question");
  useAgentChatStore.getState().appendStreamText(MAIN, "assistant", "Main answer");
  service.fork.mockImplementation(async (_source, chatId) => ({ ...base, chatId, acpSessionId: "side-session" }));
  service.get.mockResolvedValue(null);
  service.stop.mockResolvedValue(undefined);
  service.prompt.mockResolvedValue(undefined as never);
  service.renameHistory.mockResolvedValue(undefined as never);
  service.saveTranscript.mockResolvedValue(undefined as never);
  service.setConfigOption.mockResolvedValue(undefined as never);
  vi.mocked(openSideChatBeside).mockReturnValue(true);
});

describe("/side in the composer", () => {
  it("forks, sends the question once to the side chat and leaves the main chat alone", async () => {
    const before = structuredClone(chat(MAIN).items);
    composer();
    type("/side why this way?");
    enter(); enter();
    await waitFor(() => expect(service.prompt).toHaveBeenCalledOnce());
    expect(service.fork).toHaveBeenCalledExactlyOnceWith(MAIN, childId(), "/repo", true);
    const [target, blocks] = service.prompt.mock.calls[0];
    expect(target).toBe(childId());
    expect(blocks[blocks.length - 1]).toEqual({ type: "text", text: "why this way?" });
    expect(JSON.stringify(blocks)).not.toContain("/side");
    await waitFor(() => expect(input()).toHaveValue(""));
    expect(chat(MAIN).items).toEqual(before);
    expect(chat(childId()).items.filter((item) => item.type === "user").map((item) => item.text)).toEqual(["Main question", "why this way?"]);
    expect(chat(childId()).pendingHandoff).toBeNull();
  });

  it.each([{}, { metaKey: true }])("is never queued or steered while generating (%o)", async (keys) => {
    setMain({ phase: "generating" });
    composer(true);
    type("/btw is it done?");
    enter(keys);
    await waitFor(() => expect(service.prompt).toHaveBeenCalledOnce());
    expect(service.prompt.mock.calls[0][0]).not.toBe(MAIN);
    expect(service.steer).not.toHaveBeenCalled();
    expect(useChatQueueStore.getState().queues[MAIN]).toBeUndefined();
  });

  it("keeps the text and explains when the engine cannot fork mid-turn", async () => {
    setMain({ phase: "generating" });
    service.fork.mockRejectedValue({ code: "ACP_FORK_BUSY", message: "busy" });
    composer(true);
    type("/side still running?");
    enter();
    expect(await screen.findByRole("alert")).toHaveTextContent("after the current reply finishes");
    expect(input()).toHaveValue("/side still running?");
    expect(service.prompt).not.toHaveBeenCalled();
    expect(openSideChatBeside).not.toHaveBeenCalled();
    expect(Object.keys(useAgentChatStore.getState().chats)).toEqual([MAIN]);
  });

  it("keeps words typed while the side chat was opening", async () => {
    let finish!: (snapshot: AcpChatSnapshot) => void;
    service.fork.mockImplementation(() => new Promise((resolve) => { finish = resolve; }));
    composer();
    type("/side one"); enter();
    expect(await screen.findByRole("status")).toBeInTheDocument();
    type("/side one\nnext thing");
    await act(async () => finish({ ...base, acpSessionId: "side-session" }));
    await waitFor(() => expect(input()).toHaveValue("next thing"));
    expect(service.fork).toHaveBeenCalledOnce();
  });

  it("only treats it as a command in first position", async () => {
    composer();
    type("see /side here"); enter();
    await waitFor(() => expect(service.prompt).toHaveBeenCalledOnce());
    expect(service.prompt.mock.calls[0][0]).toBe(MAIN);
    expect(service.fork).not.toHaveBeenCalled();
  });

  it("lists /side among the slash suggestions", () => {
    composer();
    type("/si");
    expect(screen.getByText("/simplify")).toBeInTheDocument();
    expect(screen.getByText("/side")).toBeInTheDocument();
  });
});

describe("side chat sessions", () => {
  const start = (patch = {}) => startSideChat({ parentId: MAIN, cwd: "/repo", question: "Q", ...patch });

  it("carries over the main chat's model and mode before sending", async () => {
    const options = (model: string, mode: string) => [
      { configId: "mode", category: "mode" as const, currentValue: mode, options: [{ value: "plan" }, { value: "default" }] },
      { configId: "model", category: "model" as const, currentValue: model, options: [{ value: "small" }, { value: "big" }] },
    ];
    setMain({ configOptions: options("small", "plan") });
    service.fork.mockImplementation(async (_source, chatId) => ({ ...base, chatId, acpSessionId: "side-session", configOptions: options("big", "default") }));
    await start();
    expect(service.setConfigOption.mock.calls.map((call) => call.slice(1))).toEqual([["model", "small"], ["mode", "plan"]]);
    expect(service.setConfigOption.mock.invocationCallOrder[1]).toBeLessThan(service.prompt.mock.invocationCallOrder[0]);
  });

  it("does not send with different settings; the question waits in the side chat", async () => {
    setMain({ configOptions: [{ configId: "mode", category: "mode", currentValue: "plan" }] });
    expect(await start()).toBe(true);
    expect(service.prompt).not.toHaveBeenCalled();
    expect(draft(childId())).toBe("Q");
  });

  it("leaves a quoted selection unsent", async () => {
    await start({ question: undefined, draft: "> quote\n\n" });
    expect(service.prompt).not.toHaveBeenCalled();
    expect(draft(childId())).toBe("> quote\n\n");
  });

  it("starts a new session with an excerpt when the engine has no fork", async () => {
    setMain({ agentCapabilities: {}, launchProfileId: "profile" });
    vi.mocked(startConfiguredChat).mockImplementation(async ({ chatId }) => {
      const snapshot = { ...base, chatId, agentCapabilities: {}, acpSessionId: "fresh" };
      useAgentChatStore.getState().setSnapshot(chatId, snapshot);
      return snapshot;
    });
    await start();
    expect(service.fork).not.toHaveBeenCalled();
    expect(startConfiguredChat).toHaveBeenCalledWith(expect.objectContaining({ engineId: "claude", cwd: "/repo", launchProfileId: "profile", autoApproveKinds: ["read"] }));
    const blocks = service.prompt.mock.calls[0][1];
    expect(JSON.stringify(blocks[0])).toContain("Main answer");
    expect(JSON.stringify(blocks[0])).not.toContain("handed off");
  });

  it("sends nothing and stops the copy when the main chat closes first", async () => {
    service.fork.mockImplementation(async (_source, chatId) => {
      useAgentChatStore.getState().dropChat(MAIN);
      return { ...base, chatId, acpSessionId: "side-session" };
    });
    expect(await start()).toBe(false);
    expect(service.prompt).not.toHaveBeenCalled();
    expect(service.stop).toHaveBeenCalledOnce();
    expect(useAgentChatStore.getState().chats).toEqual({});
  });

  it("does not resend a rejected question", async () => {
    service.prompt.mockRejectedValue(new Error("offline"));
    await start();
    await waitFor(() => expect(chat(childId()).rejectedPrompt?.text).toBe("Q"));
    expect(service.prompt).toHaveBeenCalledOnce();
  });

  it("adds only its own latest answer to the main draft, without sending", async () => {
    useAgentChatDraftStore.getState().setText(MAIN, acquireChatDraft(MAIN), "unfinished");
    await start();
    const id = childId();
    render(<SideChatBar chatId={id} />);
    expect(screen.getByText("From: Main question")).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Add to main chat" })).toBeDisabled();
    act(() => {
      useAgentChatStore.getState().appendStreamText(id, "assistant", "Side answer\nline two");
      useAgentChatStore.getState().setSnapshot(id, { ...base, chatId: id, acpSessionId: "side-session" });
    });
    service.prompt.mockClear();
    fireEvent.click(screen.getByRole("button", { name: "Add to main chat" }));
    expect(draft(MAIN)).toBe("unfinished\n\n> Side answer\n> line two\n\n");
    expect(service.prompt).not.toHaveBeenCalled();
    expect(screen.getByRole("button", { name: "Added to the main chat's input box" })).toBeDisabled();
    act(() => useAgentChatStore.getState().dropChat(MAIN));
    expect(screen.getByText("Main chat is closed")).toBeInTheDocument();
  });
});
