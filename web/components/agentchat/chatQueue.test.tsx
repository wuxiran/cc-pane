import "@/i18n";
import { act, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { TooltipProvider } from "@/components/ui/tooltip";
import { agentChatService } from "@/services/agentChatService";
import { useAgentChatDraftStore, acquireChatDraft } from "@/stores/useAgentChatDraftStore";
import { useAgentChatStore } from "@/stores/useAgentChatStore";
import { pauseQueueAfterTurn, useChatQueueStore } from "@/stores/useChatQueueStore";
import type { AcpChatPhase } from "@/types/agentChat";
import ChatComposer from "./ChatComposer";
import { sendQueuedNow } from "./chatQueue";

vi.mock("@/services/agentChatService", () => ({
  agentChatService: { prompt: vi.fn(), steer: vi.fn(), cancel: vi.fn() },
}));
vi.mock("@/services/skillService", () => ({
  skillService: { listProjectSkills: vi.fn().mockResolvedValue([]), listUserSkills: vi.fn().mockResolvedValue([]) },
}));
vi.mock("@/utils/errorHandler", async (importOriginal) => ({
  ...(await importOriginal<object>()),
  handleErrorSilent: vi.fn(),
}));

const CHAT = "tab-queue-test";
const service = vi.mocked(agentChatService);
const setPhase = (phase: AcpChatPhase) => act(() =>
  useAgentChatStore.getState().setSnapshot(CHAT, { chatId: CHAT, engineId: "claude", phase }));
const endTurn = async (stopReason = "end_turn") => {
  await act(async () => {
    pauseQueueAfterTurn(CHAT, stopReason);
    useAgentChatStore.getState().turnEnded(CHAT, stopReason);
    useAgentChatStore.getState().setSnapshot(CHAT, { chatId: CHAT, engineId: "claude", phase: "ready" });
  });
};
const queue = () => useChatQueueStore.getState().queues[CHAT];
const texts = () => queue()?.messages.map((message) => message.prompt.text) ?? [];
const sent = () => service.prompt.mock.calls.map(([, blocks]) => (blocks[blocks.length - 1] as { text: string }).text);
const userItems = () => useAgentChatStore.getState().chats[CHAT].items.filter((item) => item.type === "user").map((item) => item.text);

function Composer() {
  const phase = useAgentChatStore((state) => state.chats[CHAT]?.snapshot?.phase);
  return <TooltipProvider><ChatComposer chatId={CHAT} cwd="/repo" phase={phase} generating={phase === "generating"} availableCommands={[]} /></TooltipProvider>;
}
const input = () => screen.getAllByRole("textbox").slice(-1)[0];
async function type(text: string, init: object = {}) {
  await act(async () => { fireEvent.change(input(), { target: { value: text } }); });
  await act(async () => { fireEvent.keyDown(input(), { key: "Enter", ...init }); });
}

beforeEach(() => {
  vi.clearAllMocks();
  service.prompt.mockResolvedValue(undefined);
  service.cancel.mockResolvedValue(undefined);
  service.steer.mockResolvedValue("unsupported");
  useAgentChatStore.getState().dropChat(CHAT);
  acquireChatDraft(CHAT);
  setPhase("generating");
});

describe("queueing", () => {
  it("sends queued messages one per turn, in order, even without a mounted composer", async () => {
    const view = render(<Composer />);
    await type("one");
    await type("two");
    expect(texts()).toEqual(["one", "two"]);
    expect(useAgentChatDraftStore.getState().drafts[CHAT].text).toBe("");
    expect(service.prompt).not.toHaveBeenCalled();
    view.unmount();
    await endTurn();
    expect(sent()).toEqual(["one"]);
    expect(texts()).toEqual(["two"]);
    await endTurn();
    expect(sent()).toEqual(["one", "two"]);
    expect(queue()).toBeUndefined();
    expect(userItems()).toEqual(["one", "two"]);
  });

  it("pauses on stop, lets a new message through, and resumes on request", async () => {
    render(<Composer />);
    await type("later");
    await act(async () => { fireEvent.click(screen.getByRole("button", { name: "停止" })); });
    await endTurn("cancelled");
    expect(service.prompt).not.toHaveBeenCalled();
    await type("urgent");
    expect(sent()).toEqual(["urgent"]);
    await endTurn();
    expect(sent()).toEqual(["urgent"]);
    await act(async () => { fireEvent.click(screen.getByRole("button", { name: "继续发送" })); });
    expect(sent()).toEqual(["urgent", "later"]);
  });

  it.each(["error", "refusal", "cancelled"])("pauses when the turn ends with %s", async (reason) => {
    render(<Composer />);
    await type("later");
    await endTurn(reason);
    expect(service.prompt).not.toHaveBeenCalled();
    expect(queue().paused).toBe(true);
  });

  it("puts a message back when sending it fails, without a duplicate retry", async () => {
    render(<Composer />);
    await type("one");
    await type("two");
    service.prompt.mockRejectedValueOnce(new Error("offline"));
    await endTurn();
    await waitFor(() => expect(texts()).toEqual(["one", "two"]));
    expect(queue().paused).toBe(true);
    expect(service.prompt).toHaveBeenCalledTimes(1);
    expect(useAgentChatStore.getState().chats[CHAT].rejectedPrompt).toBeNull();
    expect(userItems()).toEqual([]);
  });

  it("holds a message while it is edited and sends the new text and references", async () => {
    render(<Composer />);
    await type("old");
    await act(async () => { fireEvent.keyDown(input(), { key: "ArrowUp", altKey: true }); });
    await endTurn();
    expect(service.prompt).not.toHaveBeenCalled();
    const editor = screen.getByRole("textbox", { name: "编辑" });
    await act(async () => { fireEvent.change(editor, { target: { value: "new @a.ts" } }); });
    await act(async () => { fireEvent.keyDown(editor, { key: "Enter" }); });
    expect(service.prompt.mock.calls[0][1]).toEqual([
      { type: "resource_link", uri: "file:///repo/a.ts", name: "a.ts" },
      { type: "text", text: "new @a.ts" },
    ]);
  });

  it("drops the queue with the chat and pauses it when the session exits", async () => {
    render(<Composer />);
    await type("later");
    setPhase("exited");
    expect(queue().paused).toBe(true);
    act(() => useAgentChatStore.getState().dropChat(CHAT));
    expect(queue()).toBeUndefined();
  });
});

describe("steering", () => {
  it("adds the message to the running turn when the engine accepts it", async () => {
    service.steer.mockResolvedValue("accepted");
    render(<Composer />);
    await type("also", { metaKey: true });
    expect(service.steer).toHaveBeenCalledWith(CHAT, [{ type: "text", text: "also" }]);
    expect(userItems()).toEqual(["also"]);
    expect(queue()).toBeUndefined();
    expect(service.cancel).not.toHaveBeenCalled();
    await endTurn();
    expect(service.prompt).not.toHaveBeenCalled();
  });

  it("interrupts engines that cannot steer, then sends it before the rest", async () => {
    render(<Composer />);
    await type("later");
    await type("now", { ctrlKey: true });
    expect(service.cancel).toHaveBeenCalledTimes(1);
    expect(texts()).toEqual(["now", "later"]);
    await endTurn("cancelled");
    expect(sent()).toEqual(["now"]);
    expect(queue().paused).toBe(false);
    await endTurn();
    expect(sent()).toEqual(["now", "later"]);
  });

  it("waits for the next turn without interrupting when the turn declines it", async () => {
    service.steer.mockResolvedValue("deferred");
    render(<Composer />);
    await type("use $review", { metaKey: true });
    expect(service.cancel).not.toHaveBeenCalled();
    await endTurn();
    expect(sent()).toEqual(["use $review"]);
  });

  it("never resends on its own when delivery is unknown", async () => {
    service.steer.mockRejectedValue(new Error("timeout"));
    render(<Composer />);
    await type("maybe", { metaKey: true });
    await endTurn();
    expect(service.prompt).not.toHaveBeenCalled();
    expect(texts()).toEqual(["maybe"]);
    expect(queue().paused).toBe(true);
  });

  it("keeps the message when the user stops while steering is in flight", async () => {
    let finish!: (value: "deferred") => void;
    service.steer.mockReturnValue(new Promise((resolve) => { finish = resolve; }));
    render(<Composer />);
    await type("now", { metaKey: true });
    await act(async () => { fireEvent.keyDown(input(), { key: "Escape" }); });
    await endTurn("cancelled");
    await act(async () => finish("deferred"));
    expect(service.prompt).not.toHaveBeenCalled();
    expect(texts()).toEqual(["now"]);
  });

  it("sends a paused message directly when the chat is idle", async () => {
    render(<Composer />);
    await type("one");
    await type("two");
    await endTurn("cancelled");
    await act(async () => sendQueuedNow(CHAT, queue().messages[1].id));
    expect(sent()).toEqual(["two"]);
    expect(texts()).toEqual(["one"]);
  });
});

describe("after stop, before the turn has ended", () => {
  const stop = () => act(async () => { fireEvent.click(screen.getByRole("button", { name: "停止" })); });

  it("sends what is typed next as soon as the turn ends and keeps the older queue paused", async () => {
    render(<Composer />);
    await type("old");
    await stop();
    await type("instead");
    await type("and this", { metaKey: true });
    expect(service.steer).not.toHaveBeenCalled();
    await endTurn("cancelled");
    expect(sent()).toEqual(["instead"]);
    await endTurn();
    expect(sent()).toEqual(["instead", "and this"]);
    await endTurn();
    expect(texts()).toEqual(["old"]);
    expect(queue().paused).toBe(true);
  });

  it("goes back to normal once the stopped turn is over", async () => {
    render(<Composer />);
    await stop();
    await endTurn("cancelled");
    setPhase("generating");
    await type("later");
    await endTurn("error");
    expect(service.prompt).not.toHaveBeenCalled();
    expect(queue().paused).toBe(true);
  });
});

describe("input method keys", () => {
  it("does not send, pick or stop while a candidate is being chosen", async () => {
    render(<Composer />);
    await type("ni", { keyCode: 229 });
    await act(async () => { fireEvent.keyDown(input(), { key: "Escape", keyCode: 229 }); });
    fireEvent.compositionStart(input());
    fireEvent.compositionEnd(input());
    await act(async () => { fireEvent.keyDown(input(), { key: "Enter" }); });
    expect(queue()).toBeUndefined();
    expect(service.cancel).not.toHaveBeenCalled();
    await act(async () => { await new Promise((resolve) => setTimeout(resolve, 5)); });
    await act(async () => { fireEvent.keyDown(input(), { key: "Enter" }); });
    expect(texts()).toEqual(["ni"]);
  });

  it("keeps an edited queued message open", async () => {
    render(<Composer />);
    await type("old");
    await act(async () => { fireEvent.keyDown(input(), { key: "ArrowUp", altKey: true }); });
    const editor = screen.getByRole("textbox", { name: "编辑" });
    for (const key of ["Enter", "Escape"]) await act(async () => { fireEvent.keyDown(editor, { key, keyCode: 229 }); });
    expect(queue().editing).not.toBeNull();
  });
});
