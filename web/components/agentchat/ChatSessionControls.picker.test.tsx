import "@/i18n";
import { act, render, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { TooltipProvider } from "@/components/ui/tooltip";
import { agentChatService } from "@/services/agentChatService";
import { useAgentChatStore } from "@/stores/useAgentChatStore";
import type { AcpChatSnapshot } from "@/types/agentChat";
import ChatSessionControls from "./ChatSessionControls";
import { switchChatEngine } from "./chatEngineHandoff";
import { loadEnginePrefs, saveEngineModels } from "./enginePrefs";

vi.mock("@/services/agentChatService", () => ({ agentChatService: {
  listEngines: vi.fn(), setModel: vi.fn(), setMode: vi.fn(), setConfigOption: vi.fn(), setAutoApprove: vi.fn(),
} }));
vi.mock("./chatEngineHandoff", async (importOriginal) => ({
  ...(await importOriginal<typeof import("./chatEngineHandoff")>()),
  switchChatEngine: vi.fn().mockResolvedValue(true),
}));

const CHAT = "picker-controls";
const codex: AcpChatSnapshot = {
  chatId: CHAT, engineId: "codex-app-server", phase: "ready", acpSessionId: "s",
  configOptions: [
    { configId: "model", category: "model", type: "select", currentValue: "gpt-6", options: [{ value: "gpt-6", name: "GPT-6-Astra" }, { value: "gpt-5" }] },
    { configId: "mode", category: "mode", type: "select", currentValue: "danger-full-access",
      options: [{ value: "read-only", name: "Read only" }, { value: "danger-full-access", name: "Full access" }] },
    { configId: "reasoning_effort", type: "select", currentValue: "xhigh", options: [{ value: "high" }, { value: "xhigh" }] },
    { configId: "budget", category: "model_config", type: "select", currentValue: "a", options: [{ value: "a" }, { value: "b" }] },
  ],
};

const renderControls = (snapshot = codex) => render(
  <TooltipProvider>
    <ChatSessionControls chatId={CHAT} snapshot={snapshot} cwd="/repo" setupRecovery={false} recoverySelections={{}} onRecoverySelect={() => {}} />
  </TooltipProvider>,
);

beforeEach(() => {
  vi.clearAllMocks(); localStorage.clear();
  useAgentChatStore.getState().dropChat(CHAT);
  useAgentChatStore.getState().setSnapshot(CHAT, codex);
  vi.mocked(agentChatService.setConfigOption).mockResolvedValue(undefined);
  vi.mocked(agentChatService.listEngines).mockResolvedValue([
    { id: "codex-app-server", label: "Codex App Server", available: true, requirement: "" },
    { id: "claude", label: "Claude Code", available: true, requirement: "" },
  ]);
});

describe("ChatSessionControls with the merged model picker", () => {
  it("replaces the engine/model/access/effort chips with one chip and keeps other config chips", () => {
    renderControls();
    expect(screen.getByTestId("chat-model-picker")).toHaveTextContent("GPT-6-Astra");
    expect(screen.getByTestId("chat-model-picker")).toHaveTextContent("xhigh");
    expect(screen.queryByTestId("chat-engine-switch")).toBeNull();
    expect(screen.queryByRole("button", { name: "Full access" })).toBeNull();
    expect(screen.getByRole("button", { name: "a" })).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "权限" })).toBeInTheDocument();
  });

  it("sets model and effort in the same engine, with access in the footer", async () => {
    const user = userEvent.setup();
    renderControls();
    await user.click(screen.getByTestId("chat-model-picker"));
    const popover = await screen.findByTestId("chat-model-picker-popover");
    expect(within(popover).getByRole("button", { name: /Full access/ })).toBeInTheDocument();
    await user.click(within(popover).getByRole("radio", { name: "high" }));
    expect(agentChatService.setConfigOption).toHaveBeenCalledWith(CHAT, "reasoning_effort", "high");
    await user.click(within(popover).getByRole("option", { name: /gpt-5/ }));
    expect(agentChatService.setConfigOption).toHaveBeenCalledWith(CHAT, "model", "gpt-5");
    expect(loadEnginePrefs("codex-app-server")?.preferredModelId).toBe("gpt-5");
    expect(switchChatEngine).not.toHaveBeenCalled();
    expect(screen.queryByTestId("chat-model-picker-popover")).toBeNull();
  });

  it("picking another engine's model commits the existing handoff flow with that model preferred", async () => {
    const user = userEvent.setup();
    saveEngineModels("claude", [{ modelId: "opus", name: "Opus" }]);
    renderControls();
    await user.click(screen.getByTestId("chat-model-picker"));
    const popover = await screen.findByTestId("chat-model-picker-popover");
    await user.click(await within(popover).findByRole("button", { name: "Claude Code" }));
    expect(switchChatEngine).not.toHaveBeenCalled();
    await user.click(within(popover).getByRole("option", { name: /Opus/ }));
    await waitFor(() => expect(switchChatEngine).toHaveBeenCalledWith(expect.objectContaining({
      chatId: CHAT, cwd: "/repo", target: expect.objectContaining({ id: "claude" }),
    })));
    expect(loadEnginePrefs("claude")?.preferredModelId).toBe("opus");
  });

  it("blocks cross-engine picks while generating or awaiting permission", async () => {
    const user = userEvent.setup();
    saveEngineModels("claude", [{ modelId: "opus", name: "Opus" }]);
    act(() => useAgentChatStore.getState().setSnapshot(CHAT, { ...codex, phase: "generating" }));
    renderControls({ ...codex, phase: "generating" });
    await user.click(screen.getByTestId("chat-model-picker"));
    const popover = await screen.findByTestId("chat-model-picker-popover");
    await user.click(await within(popover).findByRole("button", { name: "Claude Code" }));
    expect(within(popover).getByText("生成中或有待处理的请求时不能切换引擎")).toBeInTheDocument();
    expect(within(popover).getByRole("option", { name: /Opus/ })).toHaveAttribute("aria-disabled", "true");
    await user.click(within(popover).getByRole("option", { name: /Opus/ }));
    expect(switchChatEngine).not.toHaveBeenCalled();
  });

  // claude-agent-acp 0.70.0 在本机 session/new 的真实 configOptions（节选）。
  const claude: AcpChatSnapshot = {
    chatId: CHAT, engineId: "claude", phase: "generating", acpSessionId: "s",
    configOptions: [
      { configId: "mode", category: "mode", type: "select", currentValue: "default",
        options: [{ value: "default", name: "Manual" }, { value: "plan", name: "Plan Mode" }] },
      { configId: "model", category: "model", type: "select", currentValue: "opus[1m]", options: [
        { value: "default", name: "Default (recommended)", description: "Opus (1M context)" },
        { value: "opus[1m]", name: "Opus (1M context)", description: "Opus 5 with 1M context" },
        { value: "claude-fable-5[1m]", name: "Fable" },
        { value: "sonnet", name: "Sonnet" },
        { value: "haiku", name: "Haiku" },
      ] },
      { configId: "effort", category: "thought_level", type: "select", currentValue: "default",
        options: [{ value: "default", name: "Default" }, { value: "high", name: "High" }] },
      { configId: "fast", category: "model_config", type: "select", currentValue: "off", description: "Faster responses on supported models",
        options: [{ value: "on", name: "On" }, { value: "off", name: "Off" }] },
      { configId: "agent", type: "select", currentValue: "default",
        options: [{ value: "default", name: "Default" }, { value: "check", name: "check" }] },
    ],
  };

  it("Claude: one bottom row — fast/agent fold into the picker, the default alias is merged", async () => {
    const user = userEvent.setup();
    act(() => useAgentChatStore.getState().setSnapshot(CHAT, claude));
    renderControls(claude);
    // 底栏只剩模型 chip + 权限：没有独立的 Off / Default 下拉
    expect(screen.queryByRole("button", { name: "Off" })).toBeNull();
    expect(screen.queryByRole("button", { name: "Default" })).toBeNull();
    expect(screen.getByRole("button", { name: "权限" })).toBeInTheDocument();

    await user.click(screen.getByTestId("chat-model-picker"));
    const popover = await screen.findByTestId("chat-model-picker-popover");
    const labels = within(popover).getAllByRole("option").map((option) => option.textContent ?? "");
    expect(labels[0]).toMatch(/^Opus \(1M context\)推荐/);
    expect(labels.slice(1).map((label) => label.replace(/⌘\d|Ctrl\+\d/, ""))).toEqual(["Fable", "Sonnet", "Haiku"]);
    expect(within(popover).getAllByRole("option")).toHaveLength(4);
    // agent 人设与访问模式都在选择器底栏
    expect(within(popover).getByRole("button", { name: /Manual/ })).toBeInTheDocument();
    expect(within(popover).getByRole("button", { name: /Default/ })).toBeInTheDocument();

    const fast = within(popover).getByTestId("chat-model-picker-fast");
    expect(fast).toHaveAttribute("aria-checked", "false");
    await user.click(fast);
    expect(agentChatService.setConfigOption).toHaveBeenCalledWith(CHAT, "fast", "on");
  });

  it("Claude: fast on shows on the chip; a non-default agent stays visible in the bar", () => {
    const options = claude.configOptions!.map((option) => option.configId === "fast" ? { ...option, currentValue: "on" }
      : option.configId === "agent" ? { ...option, currentValue: "check" } : option);
    renderControls({ ...claude, configOptions: options });
    expect(screen.getByTestId("chat-model-picker-fast-on")).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "check" })).toBeInTheDocument();
  });
});
