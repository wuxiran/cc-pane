import { afterEach, describe, expect, it } from "vitest";
import { createPanel } from "@/lib/paneTree";
import { groupZones } from "@/lib/workbench/canvasLayout";
import { makeSession, makeThread } from "@/test/utils/workbenchFixtures";
import { usePanesStore } from "@/stores/usePanesStore";
import { useWorkspacesStore } from "@/stores/useWorkspacesStore";
import type { Workspace } from "@/types/workspace";
import type { LayoutEntry, Tab } from "@/types";
import { setCanvasBook } from "./canvasStore";
import { layoutOfThread, NO_LAYOUT_ZONE_KEY, workspaceOfThread } from "./layoutZoning";

function layout(id: string, tabs: Tab[], workspaceName?: string): LayoutEntry {
  const rootPane = createPanel(tabs[0]);
  return { id, name: `布局-${id}`, kind: "normal", rootPane, activePaneId: rootPane.id, workspaceName };
}

function terminal(id: string, savedSessionId: string): Tab {
  return {
    id,
    title: id,
    contentType: "terminal",
    projectId: id,
    projectPath: "/repo",
    sessionId: null,
    terminalRootPane: { type: "leaf", id: `${id}-leaf`, sessionId: null, savedSessionId },
  } as Tab;
}

const empty = layout("empty", []);
const panes = {
  currentLayoutId: "empty",
  rootPane: empty.rootPane,
  layouts: [empty, layout("a", [terminal("t1", "s-1")]), layout("b", [], "ws-b")],
};

afterEach(() => setCanvasBook((book) => ({ ...book, zoneBy: "workspace" })));

describe("layoutOfThread", () => {
  it("卡归到它的会话标签所在的布局", () => {
    const thread = makeThread({ sessions: [makeSession({ sessionId: "s-1", alive: false })] });
    expect(layoutOfThread(thread, panes)).toEqual({ id: "a", name: "布局-a" });
  });

  it("没有标签：归到绑定它工作空间的布局（双击续接时就开在那里）", () => {
    const thread = makeThread({ project: { workspace: "ws-b" }, sessions: [] });
    expect(layoutOfThread(thread, panes)?.id).toBe("b");
  });

  it("都没有返回 null", () => {
    expect(layoutOfThread(makeThread({ project: { workspace: "nope" }, sessions: [] }), panes)).toBeNull();
  });
});

describe("按布局分区", () => {
  it("开关打开后 groupZones 按布局分，「不在布局里」排最后；关掉回到按工作空间", () => {
    usePanesStore.setState(panes as never);
    const inA = makeThread({ id: "x", project: { workspace: "ws-z" }, sessions: [makeSession({ sessionId: "s-1", alive: false })] });
    const inB = makeThread({ id: "y", project: { workspace: "ws-b" }, sessions: [] });
    const nowhere = makeThread({ id: "z", project: { workspace: "aaa" }, sessions: [] });

    setCanvasBook((book) => ({ ...book, zoneBy: "layout" }));
    const zones = groupZones([nowhere, inA, inB]);
    expect(zones.map((zone) => [zone.key, zone.kind, zone.taskIds])).toEqual([
      ["layout:a", "layout", ["x"]],
      ["layout:b", "layout", ["y"]],
      [NO_LAYOUT_ZONE_KEY, "none", ["z"]],
    ]);
    expect(zones[0].label).toBe("布局-a");

    setCanvasBook((book) => ({ ...book, zoneBy: "workspace" }));
    expect(groupZones([nowhere, inA, inB]).map((zone) => zone.kind)).toEqual(["workspace", "workspace", "workspace"]);
  });
});

function ws(name: string, paths: string[]): Workspace {
  return { id: name, name, createdAt: "", projects: paths.map((path, i) => ({ id: `${name}-${i}`, path })) };
}

describe("没记工作空间的卡", () => {
  const workspaces = [ws("cc-pane", ["/r/cc-pane/"]), ws("other", ["/r/x", "/r/shared"]), ws("third", ["/r/shared"])];

  it("按项目路径反查唯一登记了它的工作空间；记了的照用；有歧义或没登记返回 null", () => {
    expect(workspaceOfThread(makeThread({ project: { path: "/r/cc-pane", workspace: null } }), workspaces)).toBe("cc-pane");
    expect(workspaceOfThread(makeThread({ project: { path: "/r/cc-pane", workspace: "mine" } }), workspaces)).toBe("mine");
    expect(workspaceOfThread(makeThread({ project: { path: "/r/shared", workspace: null } }), workspaces)).toBeNull();
    expect(workspaceOfThread(makeThread({ project: { path: "/r/none", workspace: null } }), workspaces)).toBeNull();
  });

  it("按工作空间分区时和同工作空间的卡归到一个区，不再按目录名另成一区", () => {
    useWorkspacesStore.setState({ workspaces });
    const recorded = makeThread({ id: "a", project: { path: "/r/cc-pane", workspace: "cc-pane" } });
    const missing = makeThread({ id: "b", project: { path: "/r/cc-pane", workspace: null } });
    const zones = groupZones([recorded, missing]);
    expect(zones.map((zone) => [zone.key, zone.taskIds])).toEqual([["ws:cc-pane", ["a", "b"]]]);
  });
});
