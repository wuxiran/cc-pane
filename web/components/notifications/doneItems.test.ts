import { describe, expect, it } from "vitest";
import type { TerminalStatusInfo } from "@/types";
import { collectDoneItems } from "./doneItems";

const info = (sessionId: string, status: TerminalStatusInfo["status"], updatedAt: number): [string, TerminalStatusInfo] => [
  sessionId,
  { sessionId, status, lastOutputAt: updatedAt, updatedAt },
];

describe("collectDoneItems", () => {
  it("最近做完的在前；带上最后一句输入；已在「需要你」或又在等输入的不重复列", () => {
    const statusMap = new Map([info("a", "idle", 1), info("b", "exited", 5), info("c", "idle", 9), info("d", "waitingInput", 7)]);
    const items = collectDoneItems({ a: "done", b: "failed", c: "done", d: "done" }, statusMap, { a: "改登录页" }, new Set(["c"]));
    expect(items.map((item) => item.sessionId)).toEqual(["b", "a"]);
    expect(items[0].kind).toBe("failed");
    expect(items[1].prompt).toBe("改登录页");
  });
});
