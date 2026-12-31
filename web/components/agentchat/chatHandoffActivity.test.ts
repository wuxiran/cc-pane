import { describe, expect, it } from "vitest";
import type { AgentChatItem } from "@/types/agentChat";
import { HANDOFF_MAX_COMMANDS, latestHandoffPlan, recentHandoffCommands } from "./chatHandoffActivity";

function command(index: number, overrides: Partial<Extract<AgentChatItem, { type: "tool_call" }>> = {}): AgentChatItem {
  return {
    type: "tool_call", id: `tool-${index}`, at: index,
    call: { toolCallId: `call-${index}`, title: `command ${index}`, kind: "execute", status: "completed" },
    ...overrides,
  };
}

describe("latestHandoffPlan", () => {
  it("uses the latest recorded plan and preserves incomplete statuses", () => {
    const items: AgentChatItem[] = [
      { type: "plan", id: "old", at: 1, entries: [{ content: "obsolete", status: "pending" }] },
      { type: "plan", id: "new", at: 2, entries: [
        { content: "Implement", status: "completed" }, { content: "Run tests", status: "pending" },
        { content: "  Keep\nchanges local  " }, { content: " " },
      ] },
    ];
    expect(latestHandoffPlan(items)).toEqual([
      "- [completed] Implement", "- [pending] Run tests", "- [unknown] Keep changes local",
    ]);
    expect(latestHandoffPlan([...items, { type: "plan", id: "cleared", at: 3, entries: [] }])).toEqual([]);
  });
});

describe("recentHandoffCommands", () => {
  it("keeps the last eight observed command statuses in order", () => {
    const items = Array.from({ length: 20 }, (_, index) => command(index));
    const commands = recentHandoffCommands(items);
    expect(commands).toHaveLength(HANDOFF_MAX_COMMANDS);
    expect(commands[0]).toBe("- [completed] command 12");
    expect(commands[7]).toBe("- [completed] command 19");
  });
  it("ignores sub-agent calls, other tool kinds and unnamed calls", () => {
    expect(recentHandoffCommands([
      command(1, { parentToolCallId: "child" }),
      command(2, { call: { toolCallId: "read", kind: "read", title: "read secret" } }),
      command(3, { call: { toolCallId: "unnamed", kind: "execute" } }),
    ])).toEqual([]);
  });
  it("does not serialize raw inputs or outputs and retains failed or unknown statuses", () => {
    const items = [command(1, { call: {
      toolCallId: "failed", kind: "execute", status: "failed", title: " npm\nrun test ",
      rawInput: { apiKey: "private-key" }, rawOutput: { text: "private-output" },
    } }), command(2, { call: { toolCallId: "unknown", kind: "execute", title: "inspect" } })];
    expect(recentHandoffCommands(items)).toEqual(["- [failed] npm run test", "- [unknown] inspect"]);
  });
});
