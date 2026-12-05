import { describe, expect, it } from "vitest";
import {
  countLaunchUsage, NEW_TAB_AGENT_CHAT_ITEM, NEW_TAB_TERMINAL_ITEM, NEW_TAB_USAGE_WINDOW_MS, orderByUsage,
} from "./newTabStartOrder";

const NOW = Date.parse("2026-12-04T12:00:00Z");
const daysAgo = (days: number) => new Date(NOW - days * 24 * 60 * 60 * 1000).toISOString();
const launch = (cliTool: string | undefined, days: number, projectPath = "/repo/a") =>
  ({ cliTool, launchedAt: daysAgo(days), projectPath });
const chat = (days: number, cwd = "/repo/a") => ({ createdAt: NOW - days * 24 * 60 * 60 * 1000, cwd });

describe("countLaunchUsage", () => {
  it("counts launches per CLI, terminal and agent chat inside the window, globally and per project", () => {
    const usage = countLaunchUsage([
      launch("codex", 1), launch("codex", 2, "/repo/b"), launch("Claude", 3),
      launch("none", 1), launch(undefined, 1), launch("gemini", 31),
    ], [chat(1), chat(5, "/repo/b"), chat(40)], "/repo/a", NOW);
    expect(usage.global).toEqual({ codex: 2, claude: 1, none: 1, [NEW_TAB_AGENT_CHAT_ITEM]: 2 });
    expect(usage.project).toEqual({ codex: 1, claude: 1, none: 1, [NEW_TAB_AGENT_CHAT_ITEM]: 1 });
  });

  it("ignores unparsable timestamps and has no project counts without a project", () => {
    const usage = countLaunchUsage([{ cliTool: "codex", launchedAt: "garbage", projectPath: "" }, launch("codex", 0)],
      [], "", NOW, NEW_TAB_USAGE_WINDOW_MS);
    expect(usage).toEqual({ global: { codex: 1 }, project: {} });
  });
});

describe("orderByUsage", () => {
  const defaults = ["claude", "codex", "gemini", NEW_TAB_TERMINAL_ITEM, NEW_TAB_AGENT_CHAT_ITEM];

  it("keeps the default order without history", () => {
    expect(orderByUsage(defaults, { global: {}, project: {} })).toEqual(defaults);
  });

  it("puts the most used first and breaks ties by project usage, then default order", () => {
    const order = orderByUsage(defaults, {
      global: { codex: 5, [NEW_TAB_AGENT_CHAT_ITEM]: 3, gemini: 3, none: 1 },
      project: { gemini: 2 },
    });
    expect(order).toEqual(["codex", "gemini", NEW_TAB_AGENT_CHAT_ITEM, NEW_TAB_TERMINAL_ITEM, "claude"]);
  });

  it("works for launcher ids it has never heard of and leaves the input untouched", () => {
    const ids = ["claude", "dsh"] as const;
    expect(orderByUsage(ids, { global: { dsh: 2 }, project: {} })).toEqual(["dsh", "claude"]);
    expect(ids).toEqual(["claude", "dsh"]);
  });
});
