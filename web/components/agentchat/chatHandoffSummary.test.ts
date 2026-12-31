import { describe, expect, it } from "vitest";
import type { AgentChatItem } from "@/types/agentChat";
import { buildHandoffSummary, collectEditedFiles, collectHandoffMessages } from "./chatHandoffSummary";

let seq = 0;
const user = (text: string): AgentChatItem => ({ type: "user", id: `u${++seq}`, at: seq, text });
const assistant = (text: string, parentToolCallId?: string): AgentChatItem =>
  ({ type: "assistant", id: `a${++seq}`, at: seq, text, ...(parentToolCallId ? { parentToolCallId } : {}) });
const edit = (path: string, status: "completed" | "failed" = "completed"): AgentChatItem => ({
  type: "tool_call", id: `t${++seq}`, at: seq,
  call: { toolCallId: `c${seq}`, kind: "edit", status, content: [{ type: "diff", path, oldText: "a", newText: "b" }] },
});
const opts = { fromLabel: "Claude Code · Sonnet", toLabel: "Codex" };

describe("handoff summary", () => {
  it("carries cwd, latest plan and observed command status without asserting tests passed", () => {
    const items: AgentChatItem[] = [
      user("Fix parser and keep changes local"),
      { type: "plan", id: "plan", at: 2, entries: [
        { content: "Implement parser", status: "completed" }, { content: "Validate on Windows", status: "pending" },
      ] },
      { type: "tool_call", id: "command", at: 3, call: {
        toolCallId: "test", kind: "execute", title: "npm run test", status: "failed",
        rawInput: { hidden: "private-input" }, rawOutput: "private-output",
      } },
    ];
    const summary = buildHandoffSummary(items, { ...opts, cwd: "/worktrees/parser" })!;
    expect(summary).toContain("## Working directory\n/worktrees/parser");
    expect(summary).toContain("- [pending] Validate on Windows");
    expect(summary).toContain("- [failed] npm run test");
    expect(summary).toContain("Check outputs and current Git state");
    expect(summary).not.toContain("private-input");
    expect(summary).not.toContain("private-output");
  });

  it("hands off plan or command records even without conversational text", () => {
    const items: AgentChatItem[] = [{ type: "plan", id: "plan", at: 1, entries: [{ content: "Test the fix", status: "pending" }] }];
    expect(buildHandoffSummary(items, opts)).toContain("- [pending] Test the fix");
  });

  it("preserves recent user instructions when assistant output exhausts the transcript budget", () => {
    const summary = buildHandoffSummary([
      user("Original task"), assistant("a".repeat(10000)), user("Do not modify the lockfile or push"),
      assistant("b".repeat(10000)),
    ], { ...opts, maxChars: 2_000 })!;
    expect(summary).toContain("## Latest user instructions\nDo not modify the lockfile or push");
    expect(summary.length).toBeLessThanOrEqual(2_000);
  });

  it("bounds oversized metadata and keeps a complete context wrapper", () => {
    const items: AgentChatItem[] = [user("Original request"), ...Array.from({ length: 60 }, (_, index) => edit(`src/${index}/${"f".repeat(4000)}`)),
      { type: "plan", id: "plan", at: 1, entries: Array.from({ length: 60 }, () => ({ content: "p".repeat(4000) })) },
      { type: "tool_call", id: "cmd", at: 1, call: { toolCallId: "cmd", kind: "execute", title: "c".repeat(5000) } },
    ];
    for (const maxChars of [1_000, 2_000, 12_000]) {
      const summary = buildHandoffSummary(items, { ...opts, cwd: "/" + "d".repeat(5000), maxChars })!;
      expect(summary.length).toBeLessThanOrEqual(maxChars);
      expect(summary.startsWith("<handoff_context>\n")).toBe(true);
      expect(summary.endsWith("\n</handoff_context>")).toBe(true);
      expect(summary).toContain("truncated");
    }
  });

  it("omits context when the requested budget cannot hold its wrapper and instructions", () => {
    for (const maxChars of [0, -1, 100]) {
      expect(buildHandoffSummary([user("task")], { ...opts, maxChars })).toBeNull();
    }
  });

  it("returns null when there is nothing to hand off", () => {
    expect(buildHandoffSummary([{ type: "notice", id: "n", at: 1, text: "x" }], opts)).toBeNull();
  });

  it("keeps every turn in order when under budget, skipping sub-agent output and notices", () => {
    const items = [user("Fix the bug"), assistant("Looking"), edit("src/a.ts"), assistant("Done"),
      assistant("sub-agent noise", "task-1"), { type: "notice", id: "n", at: 1, text: "notice" } as AgentChatItem, user("Thanks")];
    expect(collectHandoffMessages(items).map((message) => message.role)).toEqual(["user", "assistant", "user"]);
    const summary = buildHandoffSummary(items, opts)!;
    expect(summary).toContain("Claude Code · Sonnet");
    expect(summary).toContain("[User]\nFix the bug");
    expect(summary).toContain("[Assistant]\nLooking\n\nDone");
    expect(summary).not.toContain("sub-agent noise");
    expect(summary).not.toContain("omitted");
    expect(summary.indexOf("Fix the bug")).toBeLessThan(summary.indexOf("Thanks"));
    expect(summary).toContain("## Files changed in this conversation\n- src/a.ts");
  });

  it("truncates a single oversized message", () => {
    const summary = buildHandoffSummary([user("x".repeat(5000))], { ...opts, maxMessageChars: 100 })!;
    expect(summary).toContain("…[truncated]");
    expect(summary.length).toBeLessThan(1000);
  });

  it("keeps the first user prompt plus the most recent turns and notes the omission", () => {
    const items: AgentChatItem[] = [user("ORIGINAL TASK")];
    for (let index = 0; index < 40; index += 1) {
      items.push(assistant(`reply ${index} ${"r".repeat(600)}`), user(`follow-up ${index} ${"q".repeat(300)}`));
    }
    const summary = buildHandoffSummary(items, opts)!;
    expect(summary.length).toBeLessThanOrEqual(12_000);
    expect(summary).toContain("ORIGINAL TASK");
    expect(summary).toMatch(/\[… \d+ earlier message\(s\) omitted …\]/);
    expect(summary).toContain("follow-up 39");
    expect(summary).not.toContain("follow-up 0 ");
    expect(summary.indexOf("ORIGINAL TASK")).toBeLessThan(summary.indexOf("omitted"));
    expect(summary.indexOf("omitted")).toBeLessThan(summary.indexOf("follow-up 39"));
  });

  it("lists edited files once, ignoring failed edits and read-only tools", () => {
    const read: AgentChatItem = { type: "tool_call", id: "r", at: 1,
      call: { toolCallId: "r", kind: "read", status: "completed", locations: [{ path: "src/read.ts" }] } };
    const moved: AgentChatItem = { type: "tool_call", id: "m", at: 1,
      call: { toolCallId: "m", kind: "move", status: "completed", locations: [{ path: "src/moved.ts" }] } };
    const items = [edit("src/a.ts"), edit("src/a.ts"), edit("src/failed.ts", "failed"), read, moved, edit("src/b.ts")];
    expect(collectEditedFiles(items)).toEqual(["src/a.ts", "src/moved.ts", "src/b.ts"]);
    const summary = buildHandoffSummary(items, opts)!;
    expect(summary).not.toContain("Earlier conversation");
    expect(summary).toContain("- src/b.ts");
  });
});
