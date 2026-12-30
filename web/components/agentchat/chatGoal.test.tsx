import "@/i18n";
import { act, fireEvent, render, screen } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { TooltipProvider } from "@/components/ui/tooltip";
import { agentChatService } from "@/services/agentChatService";
import { acquireChatDraft, useAgentChatDraftStore } from "@/stores/useAgentChatDraftStore";
import { useAgentChatStore } from "@/stores/useAgentChatStore";
import { useChatQueueStore } from "@/stores/useChatQueueStore";
import type { AcpAvailableCommand, AcpChatGoal, AcpChatPhase } from "@/types/agentChat";
import i18n from "@/i18n";
import type zh from "@/i18n/locales/zh-CN/chatGoal.json";
import ChatComposer from "./ChatComposer";
import { sendQueuedNow } from "./chatQueue";
import { parseGoalCommand } from "./chatGoal";

vi.mock("@/services/agentChatService", () => ({
  agentChatService: { prompt: vi.fn(), steer: vi.fn(), cancel: vi.fn(), goal: vi.fn() },
}));
vi.mock("@/services/skillService", () => ({
  skillService: { listProjectSkills: vi.fn().mockResolvedValue([]), listUserSkills: vi.fn().mockResolvedValue([]) },
}));
vi.mock("@/utils/errorHandler", async (importOriginal) => ({
  ...(await importOriginal<object>()),
  handleErrorSilent: vi.fn(),
}));

const CHAT = "tab-goal-test";
const CODEX = ["set", "clear", "pause", "resume"];
const CLAUDE = ["set", "clear"];
const service = vi.mocked(agentChatService);
const goalOf = (status: AcpChatGoal["status"], extra: Partial<AcpChatGoal> = {}): AcpChatGoal => ({ objective: "tests pass", status, ...extra });
const snap = (phase: AcpChatPhase, goalActions?: string[], goal?: AcpChatGoal) => act(() =>
  useAgentChatStore.getState().setSnapshot(CHAT, { chatId: CHAT, engineId: "e", phase, goalActions, goal }));
const chat = () => useAgentChatStore.getState().chats[CHAT];
const items = (type: string) => chat().items.flatMap((item) => item.type === type && "text" in item ? [item.text] : []);
const draft = () => useAgentChatDraftStore.getState().drafts[CHAT]?.text;
const say = (key: keyof typeof zh, options = {}): string => i18n.t(key, { ns: "chatGoal", ...options });

function Composer({ commands = [] }: { commands?: AcpAvailableCommand[] }) {
  const phase = useAgentChatStore((state) => state.chats[CHAT]?.snapshot?.phase);
  return <TooltipProvider><ChatComposer chatId={CHAT} cwd="/repo" phase={phase} generating={phase === "generating"} availableCommands={commands} /></TooltipProvider>;
}
const input = () => screen.getAllByRole("textbox").slice(-1)[0];
const change = (text: string) => act(async () => { fireEvent.change(input(), { target: { value: text } }); });
async function type(text: string, init: object = {}) {
  await change(text);
  // 补全菜单开着时 Enter 是选中：命令写完整后先关掉它。
  if (screen.queryByTestId("composer-suggestions")) await act(async () => { fireEvent.keyDown(input(), { key: "Escape" }); });
  await act(async () => { fireEvent.keyDown(input(), { key: "Enter", ...init }); });
}

beforeEach(() => {
  vi.clearAllMocks();
  service.prompt.mockResolvedValue(undefined);
  service.goal.mockResolvedValue("applied");
  useAgentChatStore.getState().dropChat(CHAT);
  acquireChatDraft(CHAT);
});

it("reads /goal commands without catching similar text", () => {
  expect(parseGoalCommand("/goal")).toEqual({ action: "show" });
  expect(parseGoalCommand(" /goal Clear ")).toEqual({ action: "clear" });
  expect(parseGoalCommand("/goal clear the backlog")).toEqual({ action: "set", objective: "clear the backlog" });
  expect(parseGoalCommand("/goals x")).toBeNull();
  expect(parseGoalCommand("try /goal x")).toBeNull();
});

describe("setting a goal", () => {
  it("starts a turn through the goal API, never as a prompt", async () => {
    service.goal.mockResolvedValue("started");
    snap("ready", CODEX);
    render(<Composer />);
    await type("/goal tests pass");
    expect(service.goal).toHaveBeenCalledExactlyOnceWith(CHAT, { action: "set", objective: "tests pass" });
    expect(service.prompt).not.toHaveBeenCalled();
    expect(items("user")).toEqual(["/goal tests pass"]);
    expect(chat().snapshot?.phase).toBe("generating");
  });

  it("does not get stuck generating when no turn started", async () => {
    snap("ready", CODEX);
    render(<Composer />);
    await type("/goal tests pass");
    expect(chat().snapshot?.phase).toBe("ready");
    expect(chat().pendingPrompt).toBeNull();
  });

  it("applies at once mid-turn where the engine allows it, and gives the text back on failure", async () => {
    snap("generating", CODEX);
    render(<Composer />);
    await type("/goal tests pass");
    expect(service.goal).toHaveBeenCalledTimes(1);
    expect(useChatQueueStore.getState().queues[CHAT]).toBeUndefined();
    expect(items("user")).toEqual(["/goal tests pass"]);
    service.goal.mockRejectedValue(new Error("too long"));
    await type("/goal something else");
    expect(draft()).toBe("/goal something else");
    expect(items("user")).toEqual(["/goal tests pass"]);
    expect(items("notice")).toEqual([say("failed", { error: "too long" })]);
  });

  it("waits for the turn to end on engines that run a goal inside one turn, and never steers it", async () => {
    snap("generating", CLAUDE);
    render(<Composer />);
    await type("/goal tests pass", { metaKey: true });
    expect(service.steer).not.toHaveBeenCalled();
    expect(service.goal).not.toHaveBeenCalled();
    service.goal.mockResolvedValue("started");
    await act(async () => useAgentChatStore.getState().setSnapshot(CHAT, { chatId: CHAT, engineId: "e", phase: "ready", goalActions: CLAUDE }));
    expect(service.goal).toHaveBeenCalledTimes(1);
    expect(service.prompt).not.toHaveBeenCalled();
  });
});

describe("engines without goals", () => {
  it("says so and keeps the text", async () => {
    snap("ready");
    render(<Composer />);
    await type("/goal tests pass");
    expect(service.goal).not.toHaveBeenCalled();
    expect(service.prompt).not.toHaveBeenCalled();
    expect(draft()).toBe("/goal tests pass");
    expect(items("notice")).toEqual([say("unsupported")]);
  });

  it("does not send a queued /goal as a message either", async () => {
    snap("generating");
    const id = useChatQueueStore.getState().enqueue(CHAT, { text: "/goal x", promptBlocks: [{ type: "text", text: "/goal x" }] });
    await act(async () => { await sendQueuedNow(CHAT, id); });
    snap("ready");
    await act(async () => {});
    expect(service.steer).not.toHaveBeenCalled();
    expect(service.prompt).not.toHaveBeenCalled();
    const queue = useChatQueueStore.getState().queues[CHAT];
    expect(queue.paused).toBe(true);
    expect(queue.messages.map((message) => message.prompt.text)).toEqual(["/goal x"]);
  });

  it("leaves the command alone when the agent advertises its own", async () => {
    snap("ready");
    const commands = [{ name: "goal", description: "native" }];
    act(() => useAgentChatStore.getState().applySessionUpdate(CHAT, { sessionId: "s", update: { sessionUpdate: "available_commands_update", availableCommands: commands } }));
    render(<Composer commands={commands} />);
    await type("/goal tests pass");
    expect(service.prompt).toHaveBeenCalledTimes(1);
  });
});

describe("controls", () => {
  it("shows state and progress, and offers only what the engine supports", async () => {
    snap("generating", CODEX, goalOf("active", { tokensUsed: 12_300, timeUsedSeconds: 125 }));
    render(<Composer />);
    expect(screen.getByTestId("chat-goal-bar")).toHaveTextContent("12.3k");
    await act(async () => { fireEvent.click(screen.getByRole("button", { name: say("pause") })); });
    expect(service.goal).toHaveBeenLastCalledWith(CHAT, { action: "pause" });
    snap("ready", CODEX, goalOf("paused"));
    await act(async () => { fireEvent.click(screen.getByRole("button", { name: say("resume") })); });
    expect(service.goal).toHaveBeenLastCalledWith(CHAT, { action: "resume" });
    snap("ready", CLAUDE, goalOf("active"));
    expect(screen.queryByRole("button", { name: say("pause") })).toBeNull();
    expect(screen.getByTestId("chat-goal-bar")).toHaveTextContent(say("status_waiting"));
    await act(async () => { fireEvent.click(screen.getByRole("button", { name: say("clear") })); });
    expect(service.goal).toHaveBeenLastCalledWith(CHAT, { action: "clear" });
  });

  it("answers /goal, refuses pause where unsupported, and suggests the commands", async () => {
    snap("ready", CLAUDE, goalOf("active"));
    render(<Composer />);
    await type("/goal");
    await type("/goal pause");
    expect(service.goal).not.toHaveBeenCalled();
    expect(items("notice")).toEqual([say("current", { objective: "tests pass", status: say("status_waiting") }), say("actionUnsupported")]);
    await change("/go");
    expect(screen.getAllByRole("option").map((option) => option.textContent)).toEqual([
      `/goal${say("commandSet")}`, `/goal clear${say("commandClear")}`,
    ]);
  });

  it("writes completion into the transcript once, after the turn", () => {
    snap("generating", CODEX, goalOf("active"));
    snap("generating", CODEX, goalOf("complete"));
    expect(items("notice")).toEqual([]);
    snap("ready", CODEX, goalOf("complete"));
    snap("ready", CODEX, goalOf("complete"));
    expect(items("notice")).toEqual([say("completed", { objective: "tests pass" })]);
  });

  it("does not announce a goal that was already complete when the session came back", () => {
    snap("starting");
    snap("ready", CODEX, goalOf("complete"));
    expect(items("notice")).toEqual([]);
  });
});
