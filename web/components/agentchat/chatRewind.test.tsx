import "@/i18n";
import { act, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { TooltipProvider } from "@/components/ui/tooltip";
import { agentChatService } from "@/services/agentChatService";
import { agentRuntimeService } from "@/services/agentRuntimeService";
import { turnCheckpointService } from "@/services/turnCheckpointService";
import { useAgentChatDraftStore, acquireChatDraft } from "@/stores/useAgentChatDraftStore";
import { useAgentChatRemoteStore } from "@/stores/useAgentChatRemoteStore";
import { useAgentChatStore } from "@/stores/useAgentChatStore";
import { useChatQueueStore } from "@/stores/useChatQueueStore";
import { useChatRewindStore } from "@/stores/useChatRewindStore";
import type { AcpChatSnapshot, AgentChatItem } from "@/types/agentChat";
import ChatTurnView from "./ChatTurnView";
import { groupChatItems } from "./chatTurns";
import { buildRewindRequest, composeEditedPrompt, readEditableMessage, type UserItem } from "./chatRewindMessage";

vi.mock("@/services/runtime", async (importOriginal) => ({ ...(await importOriginal<object>()), isTauriRuntime: () => true }));
vi.mock("@/services/agentChatService", () => ({ agentChatService: {
  start: vi.fn(), get: vi.fn(), setMode: vi.fn(), setModel: vi.fn(), setConfigOption: vi.fn(),
  prompt: vi.fn(), saveTranscript: vi.fn(), rewind: vi.fn(),
} }));
vi.mock("@/services/agentRuntimeService", () => ({ agentRuntimeService: { events: vi.fn() } }));
vi.mock("@/services/turnCheckpointService", () => ({ turnCheckpointService: { list: vi.fn(), reviewSince: vi.fn(), restoreSince: vi.fn() } }));
vi.mock("@/utils/errorHandler", async (importOriginal) => ({ ...(await importOriginal<object>()), handleErrorSilent: vi.fn() }));

const CHAT = "tab-rewind-test";
const service = vi.mocked(agentChatService);
const checkpoints = vi.mocked(turnCheckpointService);
const old: AcpChatSnapshot = {
  chatId: CHAT, engineId: "claude", phase: "ready", acpSessionId: "old", launchProfileId: "work", autoApproveKinds: ["read"],
  configOptions: [{ configId: "mode", category: "mode", currentValue: "plan", options: [{ value: "plan" }, { value: "default" }] }],
};
const fresh: AcpChatSnapshot = {
  ...old, acpSessionId: "new",
  configOptions: [{ configId: "mode", category: "mode", currentValue: "default", options: [{ value: "plan" }, { value: "default" }] }],
};
const image = { name: "a.png", mimeType: "image/png", data: "AA==", kind: "image" as const };
const imageBlock = { type: "image", mimeType: "image/png", data: "AA==" };
const items: AgentChatItem[] = [
  { type: "user", id: "u1", at: 100, text: "first", promptBlocks: [{ type: "text", text: "first" }] },
  { type: "assistant", id: "a1", at: 110, text: "reply one" },
  { type: "user", id: "u2", at: 200, text: "second", attachments: [image], attachmentLabels: ["a.png"],
    promptBlocks: [imageBlock, { type: "text", text: "second" }] },
  { type: "assistant", id: "a2", at: 210, text: "reply two" },
  { type: "user", id: "u3", at: 300, text: "third", promptBlocks: [{ type: "text", text: "third" }] },
];
const chat = () => useAgentChatStore.getState().chats[CHAT];
const edit = () => useChatRewindStore.getState().edits[CHAT];
const ids = () => chat().items.map((item) => item.id);

function View() {
  const all = useAgentChatStore((state) => state.chats[CHAT]?.items ?? []);
  return <TooltipProvider>{groupChatItems(all).map((turn) => (
    <ChatTurnView key={turn.id} turn={turn} engineLabel="x" streaming={false} chatId={CHAT} cwd="/repo" onOpenLocation={vi.fn()} onPlanToTodo={vi.fn()} />
  ))}</TooltipProvider>;
}
const buttons = () => screen.queryAllByRole("button", { name: "从这里编辑" });
async function openSecond(text = "second, edited") {
  await act(async () => { fireEvent.click(buttons()[1]); });
  await act(async () => { fireEvent.change(screen.getByRole("textbox", { name: "编辑消息" }), { target: { value: text } }); });
}
const click = (name: string) => act(async () => { fireEvent.click(screen.getByRole("button", { name })); });

function coverFiles() {
  const record = { id: "cp2", chatId: CHAT, turnId: "run2", createdAt: new Date(205).toISOString() };
  checkpoints.list.mockResolvedValue([record] as never);
  vi.mocked(agentRuntimeService.events).mockResolvedValue({
    events: [{ seq: 0, at: 0, kind: "user_prompt", payload: { prompt: [{ type: "text", text: "second" }] } }], hasMore: false,
  });
  checkpoints.reviewSince.mockResolvedValue({ record, revision: "r1", canRestore: true, blockedReason: null, files: [{ path: "src/a.ts" }] } as never);
}

beforeEach(() => {
  vi.resetAllMocks(); localStorage.clear();
  useAgentChatStore.getState().dropChat(CHAT);
  useChatRewindStore.setState({ edits: {} });
  useAgentChatRemoteStore.setState({ targets: {} });
  service.start.mockResolvedValue(fresh);
  service.get.mockResolvedValue(null);
  service.prompt.mockResolvedValue(undefined);
  service.saveTranscript.mockResolvedValue(undefined);
  service.setConfigOption.mockResolvedValue(undefined);
  service.rewind.mockImplementation(async (_chat, request) => request.apply ? "rewound" : "ready");
  checkpoints.list.mockResolvedValue([]);
  useAgentChatStore.getState().setSnapshot(CHAT, old);
  useAgentChatStore.setState((state) => { state.chats[CHAT].items = structuredClone(items); });
});

describe("availability", () => {
  it("is offered only for idle local chats", () => {
    render(<View />);
    expect(buttons()).toHaveLength(3);
    act(() => useAgentChatStore.getState().setSnapshot(CHAT, { ...old, phase: "generating" }));
    expect(buttons()).toHaveLength(0);
    act(() => useAgentChatStore.getState().setSnapshot(CHAT, old));
    expect(buttons()).toHaveLength(3);
    act(() => useAgentChatRemoteStore.setState({ targets: { [CHAT]: { machineId: "m" } as never } }));
    expect(buttons()).toHaveLength(0);
  });
});

describe("native rewind", () => {
  it("drops the later turns, keeps attachments and leaves the draft and queue alone", async () => {
    acquireChatDraft(CHAT);
    useAgentChatDraftStore.setState((state) => ({ drafts: { ...state.drafts, [CHAT]: { ...state.drafts[CHAT], text: "my draft" } } }));
    useChatQueueStore.getState().enqueue(CHAT, { text: "later", promptBlocks: [{ type: "text", text: "later" }] });
    useChatQueueStore.getState().setEditing(CHAT, { id: "x", text: "" });
    act(() => useChatQueueStore.getState().pause(CHAT));
    render(<View />);
    await openSecond();
    expect(screen.getByText(/模型也不再记得/)).toBeInTheDocument();
    await click("发送");
    expect(service.rewind).toHaveBeenLastCalledWith(CHAT, {
      messages: [[{ type: "text", text: "first" }], [{ type: "image" }, { type: "text", text: "second" }], [{ type: "text", text: "third" }]],
      hasPrevious: true, apply: true,
    });
    expect(service.prompt).toHaveBeenCalledTimes(1);
    expect(service.prompt).toHaveBeenCalledWith(CHAT, [imageBlock, { type: "text", text: "second, edited" }]);
    expect(ids().slice(0, 2)).toEqual(["u1", "a1"]);
    expect(chat().items).toHaveLength(3);
    expect(chat().items[2]).toMatchObject({ text: "second, edited", attachments: [image] });
    expect(edit()).toBeUndefined();
    expect(useAgentChatDraftStore.getState().drafts[CHAT].text).toBe("my draft");
    expect(useChatQueueStore.getState().queues[CHAT].paused).toBe(true);
    expect(service.start).not.toHaveBeenCalled();
  });

  it("keeps the conversation and the text when the revert fails, and can retry", async () => {
    service.rewind.mockImplementation(async (_chat, request) => {
      if (request.apply) throw new Error("timeout");
      return "ready";
    });
    render(<View />);
    await openSecond();
    await click("发送");
    expect(ids()).toEqual(items.map((item) => item.id));
    expect(chat().setup).toBeNull();
    expect(service.prompt).not.toHaveBeenCalled();
    expect(screen.getByRole("textbox", { name: "编辑消息" })).toHaveValue("second, edited");
    expect(screen.getByRole("alert")).toHaveTextContent("timeout");
    service.rewind.mockResolvedValue("rewound");
    service.rewind.mockResolvedValueOnce("ready");
    await click("发送");
    await waitFor(() => expect(service.prompt).toHaveBeenCalledTimes(1));
  });

  it("asks again before restarting when the engine refuses at the last moment", async () => {
    service.rewind.mockImplementation(async (_chat, request) => request.apply ? "unsupported" : "ready");
    render(<View />);
    await openSecond();
    await click("发送");
    expect(service.start).not.toHaveBeenCalled();
    expect(service.prompt).not.toHaveBeenCalled();
    expect(screen.getByRole("button", { name: "重开会话并发送" })).toBeEnabled();
    expect(edit().text).toBe("second, edited");
  });

  it("offers a retry when only the send fails", async () => {
    service.prompt.mockRejectedValue(new Error("offline"));
    render(<View />);
    await openSecond();
    await click("发送");
    expect(chat().rejectedPrompt).toMatchObject({ text: "second, edited", attachments: [image] });
    expect(service.prompt).toHaveBeenCalledTimes(1);
  });
});

describe("restart fallback", () => {
  beforeEach(() => { service.rewind.mockResolvedValue("unsupported"); });

  it("says so, then restarts with the same settings and only the earlier messages", async () => {
    render(<View />);
    await openSecond();
    expect(screen.getByText(/会重开一个会话/)).toBeInTheDocument();
    await click("重开会话并发送");
    expect(service.start).toHaveBeenCalledTimes(1);
    expect(service.start).toHaveBeenCalledWith(CHAT, "claude", "/repo", undefined, ["read"], undefined, { launchProfileId: "work" });
    expect(service.setConfigOption).toHaveBeenCalledWith(CHAT, "mode", "plan");
    const [, blocks] = service.prompt.mock.calls[0] as [string, { text?: string }[]];
    expect(blocks[0].text).toContain("reply one");
    expect(blocks[0].text).not.toContain("reply two");
    expect(blocks[0].text).not.toContain("third");
    expect(blocks.slice(1)).toEqual([imageBlock, { type: "text", text: "second, edited" }]);
    expect(ids().slice(0, 3)).toEqual(["u1", "a1", "rewind-new"]);
    expect(chat().items).toHaveLength(4);
    expect(chat().transcriptStart).toBe(3);
    expect(edit()).toBeUndefined();
  });

  it("resumes the original session when the new one does not start", async () => {
    service.start.mockRejectedValueOnce(new Error("spawn failed")).mockResolvedValueOnce(old);
    render(<View />);
    await openSecond();
    await click("重开会话并发送");
    expect(service.start.mock.calls[1][3]).toBe("old");
    expect(chat().snapshot).toMatchObject({ phase: "ready", acpSessionId: "old" });
    expect(chat().setup).toBeNull();
    expect(ids().slice(0, 5)).toEqual(items.map((item) => item.id));
    expect(service.prompt).not.toHaveBeenCalled();
    expect(edit()).toMatchObject({ text: "second, edited", running: false });
    expect(edit().error).toContain("spawn failed");
  });

  it("goes back to the original session when a setting cannot be carried over", async () => {
    service.setConfigOption.mockRejectedValueOnce(new Error("mode refused"));
    service.start.mockResolvedValueOnce(fresh).mockResolvedValueOnce(old);
    render(<View />);
    await openSecond();
    await click("重开会话并发送");
    expect(service.start).toHaveBeenCalledTimes(2);
    expect(chat().snapshot?.acpSessionId).toBe("old");
    expect(service.prompt).not.toHaveBeenCalled();
    expect(ids()).toContain("u3");
  });

  it("carries the whole conversation when the original session cannot be resumed", async () => {
    service.start.mockRejectedValueOnce(new Error("no")).mockResolvedValueOnce({ ...old, acpSessionId: "other" });
    render(<View />);
    await openSecond();
    await click("重开会话并发送");
    expect(chat().pendingHandoff?.text).toContain("third");
    expect(edit().text).toBe("second, edited");
  });

  it("keeps the old session id for Restart when everything fails", async () => {
    service.start.mockRejectedValue(new Error("no CLI"));
    render(<View />);
    await openSecond();
    await click("重开会话并发送");
    expect(chat().snapshot).toMatchObject({ phase: "failed", acpSessionId: "old" });
    expect(chat().setup).toBeNull();
    expect(edit().text).toBe("second, edited");
  });
});

describe("files", () => {
  it("keeps files by default and restores only after an explicit choice, before rewinding", async () => {
    coverFiles();
    checkpoints.restoreSince.mockResolvedValue({ restoredPaths: ["src/a.ts"], recoveryId: "x", warning: null });
    render(<View />);
    await openSecond();
    expect(checkpoints.reviewSince).toHaveBeenCalledWith(CHAT, "cp2");
    expect(screen.getByRole("radio", { name: "保留文件改动" })).toBeChecked();
    await act(async () => { fireEvent.click(screen.getByRole("radio", { name: "同时恢复文件" })); });
    expect(screen.getByRole("alert")).toHaveTextContent("src/a.ts");
    await click("恢复文件并发送");
    expect(checkpoints.restoreSince).toHaveBeenCalledWith(CHAT, "cp2", "r1");
    const applied = service.rewind.mock.invocationCallOrder[service.rewind.mock.calls.findIndex(([, request]) => request.apply)];
    expect(checkpoints.restoreSince.mock.invocationCallOrder[0]).toBeLessThan(applied);
    expect(service.prompt).toHaveBeenCalledTimes(1);
  });

  it("changes nothing when the files cannot be restored", async () => {
    coverFiles();
    checkpoints.restoreSince.mockRejectedValue(new Error("Files changed since review"));
    render(<View />);
    await openSecond();
    await act(async () => { fireEvent.click(screen.getByRole("radio", { name: "同时恢复文件" })); });
    await click("恢复文件并发送");
    expect(service.rewind.mock.calls.some(([, request]) => request.apply)).toBe(false);
    expect(ids()).toEqual(items.map((item) => item.id));
    expect(edit()).toMatchObject({ text: "second, edited", restoreFiles: false });
  });

  it.each([
    ["another turn's checkpoint", 305, "second"],
    ["a different prompt", 205, "something else"],
  ])("offers nothing for %s", async (_name, at, prompt) => {
    coverFiles();
    checkpoints.list.mockResolvedValue([{ id: "cp", chatId: CHAT, turnId: "run", createdAt: new Date(at as number).toISOString() }] as never);
    vi.mocked(agentRuntimeService.events).mockResolvedValue({
      events: [{ seq: 0, at: 0, kind: "user_prompt", payload: { prompt: [{ type: "text", text: prompt }] } }], hasMore: false,
    });
    render(<View />);
    await openSecond();
    expect(screen.queryByRole("radio")).toBeNull();
    expect(checkpoints.reviewSince).not.toHaveBeenCalled();
  });
});

describe("edited text survives transcript changes", () => {
  it("follows the message when a resume replays the history under new ids", async () => {
    render(<View />);
    await openSecond();
    act(() => useAgentChatStore.setState((state) => {
      state.chats[CHAT].items = structuredClone(items).map((item) => ({ ...item, id: `r-${item.id}` }));
    }));
    expect(edit()).toMatchObject({ itemId: "r-u2", text: "second, edited" });
  });

  it("moves the text to the paused queue when the message is gone", async () => {
    render(<View />);
    await openSecond();
    act(() => useAgentChatStore.setState((state) => { state.chats[CHAT].items = []; }));
    expect(edit()).toBeUndefined();
    const queue = useChatQueueStore.getState().queues[CHAT];
    expect(queue.paused).toBe(true);
    expect(queue.messages[0].prompt.promptBlocks).toEqual([imageBlock, { type: "text", text: "second, edited" }]);
  });
});

describe("message projection", () => {
  const user = (over: Partial<UserItem>): UserItem => ({ type: "user", id: "u", at: 1, text: "", ...over });
  const roundTrip = (item: UserItem, text: string) => composeEditedPrompt(readEditableMessage(item, "/repo"), text, "/repo")?.promptBlocks;

  it("keeps the hidden launch instructions and rebuilds @file references", () => {
    const link = { type: "resource_link", uri: "file:///repo/a.ts", name: "a.ts" };
    const item = user({ text: "see @a.ts", promptBlocks: [link, { type: "text", text: "persona\n\n---\n\nsee @a.ts" }] });
    expect(readEditableMessage(item, "/repo").text).toBe("see @a.ts");
    expect(roundTrip(item, "see @b.ts")).toEqual([
      { type: "resource_link", uri: "file:///repo/b.ts", name: "b.ts" },
      { type: "text", text: "persona\n\n---\n\nsee @b.ts" },
    ]);
  });

  it("edits replayed messages without placeholders or handoff context", () => {
    const item = user({ text: "[image]look", promptBlocks: [{ type: "text", text: "<handoff_context>x" }, imageBlock, { type: "text", text: "look" }] });
    const original = readEditableMessage(item, "/repo");
    expect(original.text).toBe("look");
    expect(original.attachments).toEqual([{ ...image, name: "image" }]);
    expect(roundTrip(item, "look again")).toEqual([imageBlock, { type: "text", text: "look again" }]);
  });

  it("reports attachments that no longer exist and refuses an empty message", () => {
    const item = user({ text: "hi", attachmentLabels: ["a.png"] });
    expect(readEditableMessage(item, "/repo").lostAttachments).toEqual(["a.png"]);
    expect(roundTrip(item, "  ")).toBeUndefined();
  });

  it("never asks the engine to rewind into an earlier session", () => {
    expect(buildRewindRequest({ items, transcriptStart: 2 }, "u1", true)).toBeNull();
    expect(buildRewindRequest({ items, transcriptStart: 2 }, "u2", true)).toMatchObject({ hasPrevious: false });
  });
});

describe("a check that does not complete", () => {
  it("asks to check again instead of restarting the conversation", async () => {
    service.rewind.mockRejectedValueOnce({ code: "ACP_TURN_IN_PROGRESS", message: "Wait" });
    render(<View />);
    await openSecond();
    expect(edit()).toMatchObject({ plan: "failed", error: "会话正忙，请稍后再试。" });
    expect(screen.queryByRole("button", { name: "重开会话并发送" })).toBeNull();
    await click("重新检查");
    expect(edit()).toMatchObject({ plan: "native", error: null, text: "second, edited" });
    expect(service.start).not.toHaveBeenCalled();
    expect(service.prompt).not.toHaveBeenCalled();
  });

  it("does not submit on an input method Enter", async () => {
    render(<View />);
    await openSecond();
    const box = screen.getByRole("textbox", { name: "编辑消息" });
    for (const key of ["Enter", "Escape"]) await act(async () => { fireEvent.keyDown(box, { key, keyCode: 229 }); });
    expect(edit()).toMatchObject({ running: false });
    expect(service.prompt).not.toHaveBeenCalled();
  });
});
