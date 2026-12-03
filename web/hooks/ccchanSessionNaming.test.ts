import { describe, expect, it } from "vitest";
import type { Tab, Workspace } from "@/types";
import type { SessionLabel } from "@/components/sidebar/workspaceTerminals";
import { resolveSessionNaming, sessionResumeIds } from "./ccchanSessionNaming";

function terminalTab(extra: Partial<Tab> = {}, leaves: Array<Record<string, unknown>> = []): Tab {
  const nodes = leaves.map((leaf, index) => ({ type: "leaf", id: `leaf-${index}`, sessionId: null, ...leaf }));
  const root = nodes.length === 0
    ? undefined
    : nodes.length === 1 ? nodes[0] : { type: "split", id: "split", direction: "horizontal", children: nodes, sizes: [50, 50] };
  return {
    id: "tab-1",
    title: "cc-pane (Claude)",
    contentType: "terminal",
    projectPath: "/work/cc-pane",
    cliTool: "claude",
    terminalRootPane: root,
    ...extra,
  } as unknown as Tab;
}

const workspaces = [
  { id: "ws-1", name: "main", path: "/work", projects: [{ id: "p1", path: "/work/cc-pane", alias: "CC Panes" }] },
] as unknown as Workspace[];

const label = (extra: Partial<SessionLabel> = {}): SessionLabel => ({ title: "", firstPrompt: "", ...extra });

describe("resolveSessionNaming — same priority as sidebar cards", () => {
  const tab = (extra: Partial<Tab> = {}) => terminalTab(extra, [{ sessionId: "s1", resumeId: "r1" }]);

  it("renamed tab title wins", () => {
    const labels = new Map([["r1", label({ title: "AI 标题", firstPrompt: "首条提问" })]]);
    const naming = resolveSessionNaming({ sessionId: "s1", tab: tab({ title: "我的名字", titleRenamed: true }), labels, workspaces });
    expect(naming.title).toBe("我的名字");
  });

  it("extracted session title beats first prompt and tab title", () => {
    const labels = new Map([["r1", label({ title: "视频剪辑工作台Skills", firstPrompt: "首条提问" })]]);
    expect(resolveSessionNaming({ sessionId: "s1", tab: tab(), labels, workspaces }).title).toBe("视频剪辑工作台Skills");
  });

  it("first prompt beats tab title and is folded to one line", () => {
    const labels = new Map([["r1", label({ firstPrompt: "  修复\n登录   问题 " })]]);
    expect(resolveSessionNaming({ sessionId: "s1", tab: tab(), labels, workspaces }).title).toBe("修复 登录 问题");
  });

  it("falls back to the tab title and reports project + CLI context", () => {
    expect(resolveSessionNaming({ sessionId: "s1", tab: tab(), workspaces })).toEqual({
      title: "cc-pane (Claude)",
      projectName: "CC Panes",
      cli: "Claude",
    });
  });

  it("uses the session's own leaf in a split tab, not a sibling's", () => {
    const split = terminalTab({}, [
      { sessionId: "s1", resumeId: "r1", cliTool: "claude" },
      { sessionId: "s2", resumeId: "r2", cliTool: "codex" },
    ]);
    const labels = new Map([["r1", label({ title: "左边" })], ["r2", label({ title: "右边" })]]);
    expect(sessionResumeIds({ sessionId: "s2", tab: split })).toEqual(["r2"]);
    expect(resolveSessionNaming({ sessionId: "s2", tab: split, labels, workspaces })).toMatchObject({
      title: "右边",
      cli: "Codex",
    });
  });
});

describe("resolveSessionNaming — tabless sessions", () => {
  it("names from the resume binding via the session index", () => {
    const labels = new Map([["r9", label({ title: "new-api 业务错误告警", cliTool: "codex", projectName: "new-api" })]]);
    expect(resolveSessionNaming({ sessionId: "abcdef1234", tab: null, boundResumeId: "r9", labels })).toEqual({
      title: "new-api 业务错误告警",
      projectName: "new-api",
      cli: "Codex",
    });
  });

  it("uses「project · CLI」when the index has no title or prompt", () => {
    const labels = new Map([["r9", label({ cliTool: "claude", projectName: "cc-pane" })]]);
    const naming = resolveSessionNaming({ sessionId: "abcdef1234", tab: null, boundResumeId: "r9", labels });
    expect(naming.title).toBe("cc-pane · Claude");
    expect(naming.title).not.toContain("abcdef12");
  });

  it("never shows the bare id when a tab exists without a title", () => {
    const tab = terminalTab({ title: "" }, [{ sessionId: "abcdef1234" }]);
    expect(resolveSessionNaming({ sessionId: "abcdef1234", tab, workspaces }).title).toBe("CC Panes · Claude");
  });

  it("uses the id prefix only as a last resort", () => {
    expect(resolveSessionNaming({ sessionId: "abcdef1234", tab: null }).title).toBe("abcdef12");
    expect(resolveSessionNaming({ sessionId: "abcdef1234", tab: null, boundResumeId: "new" }).title).toBe("abcdef12");
  });
});
