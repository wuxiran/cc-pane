import { describe, expect, it } from "vitest";
import { createPanel } from "@/lib/paneTree";
import type { Tab, TerminalStatusInfo } from "@/types";
import { pickLayoutBubble } from "./layoutPromptBubble";

function terminalTab(id: string, sessionId: string): Tab {
  return { id, title: id, contentType: "terminal", projectId: "p", projectPath: "/w", sessionId };
}

function status(sessionId: string, value: TerminalStatusInfo["status"], updatedAt = 1): TerminalStatusInfo {
  return { sessionId, status: value, lastOutputAt: 1, updatedAt };
}

function tree(...sessionIds: string[]) {
  const root = createPanel();
  root.tabs = sessionIds.map((id, i) => terminalTab(`tab-${i}`, id));
  return root;
}

describe("pickLayoutBubble", () => {
  it("多个会话时挑最需要你的：等你输入 > 出错 > 做完没看 > 运行中", () => {
    const root = tree("run", "done", "wait");
    const statusMap = new Map([
      ["run", status("run", "thinking")],
      ["done", status("done", "idle")],
      ["wait", status("wait", "waitingInput")],
    ]);
    const bubble = pickLayoutBubble(root, statusMap, { wait: "要不要删旧表？" }, { done: "done" });
    expect(bubble).toMatchObject({ sessionId: "wait", tone: "waiting", prompt: "要不要删旧表？", others: 2 });
  });

  it("没出错没等你时显示做完没看的，签名随状态和输入变化", () => {
    const root = tree("a");
    const idle = new Map([["a", status("a", "idle")]]);
    const done = pickLayoutBubble(root, idle, { a: "改登录页" }, { a: "done" });
    expect(done?.tone).toBe("done");
    const running = pickLayoutBubble(root, new Map([["a", status("a", "toolRunning")]]), { a: "改登录页" }, {});
    expect(running?.tone).toBe("running");
    expect(running?.signature).not.toBe(done?.signature);
  });

  it("看过的空闲会话、普通 shell 刷输出都不弹气泡", () => {
    const root = tree("seen", "shell");
    const statusMap = new Map([
      ["seen", status("seen", "idle")],
      ["shell", status("shell", "active")],
    ]);
    expect(pickLayoutBubble(root, statusMap, {}, {})).toBeNull();
  });

  it("进程非零退出被标记出错", () => {
    const root = tree("x");
    const bubble = pickLayoutBubble(root, new Map([["x", status("x", "exited")]]), {}, { x: "failed" });
    expect(bubble).toMatchObject({ tone: "failed", prompt: null, others: 0 });
  });
});
