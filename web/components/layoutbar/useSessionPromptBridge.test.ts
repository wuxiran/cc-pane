import { beforeEach, describe, expect, it, vi } from "vitest";

const invokeIfTauri = vi.fn();
vi.mock("@/services/runtime", () => ({
  invokeIfTauri: (...args: unknown[]) => invokeIfTauri(...args),
  listenIfTauri: vi.fn(async () => () => {}),
}));

import { useSessionPromptStore } from "@/stores/useSessionPromptStore";
import { fetchSessionPrompt } from "./useSessionPromptBridge";

beforeEach(() => {
  invokeIfTauri.mockReset();
  useSessionPromptStore.setState({ prompts: {}, liveAt: {}, promptAt: {}, turnStartedAt: {} });
});

describe("fetchSessionPrompt 轮次归属", () => {
  it("为某一轮补读：读回时仍是那一轮 → 输入归到那一轮的开始时刻", async () => {
    useSessionPromptStore.getState().markTurnStarted("s1", 1_000);
    invokeIfTauri.mockResolvedValue("补读到的");
    await fetchSessionPrompt("s1", 1_000);
    const state = useSessionPromptStore.getState();
    expect(state.prompts.s1).toBe("补读到的");
    expect(state.promptAt.s1).toBe(1_000);
  });

  it("读回时已开始新一轮：丢弃（读到的可能是新一轮的句子）", async () => {
    useSessionPromptStore.getState().markTurnStarted("s1", 1_000);
    invokeIfTauri.mockImplementation(async () => {
      useSessionPromptStore.getState().markTurnStarted("s1", 2_000);
      return "新一轮的";
    });
    await fetchSessionPrompt("s1", 1_000);
    expect(useSessionPromptStore.getState().prompts.s1).toBeUndefined();
  });

  it("不带轮次的补读（重启后等）：更新气泡文字，但不记归属时刻", async () => {
    useSessionPromptStore.getState().setPrompt("s1", "旧的", false, 500);
    invokeIfTauri.mockResolvedValue("重启后读到的");
    await fetchSessionPrompt("s1");
    const state = useSessionPromptStore.getState();
    expect(state.prompts.s1).toBe("重启后读到的");
    expect(state.promptAt.s1).toBeUndefined();
  });
});
