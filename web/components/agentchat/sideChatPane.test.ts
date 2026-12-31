import { beforeEach, describe, expect, it, vi } from "vitest";
import { usePanesStore } from "@/stores";
import { useSideChatStore } from "@/stores/useSideChatStore";
import { openSideChatBeside } from "./sideChatPane";

vi.mock("@/lib/paneContentFocus", () => ({ requestPaneContentFocus: vi.fn(), cancelPaneContentFocus: vi.fn() }));

const place = (id: string) => usePanesStore.getState().findTabAcrossLayouts(id);
const open = (chatId: string, parentId = "main") => openSideChatBeside({ chatId, parentId, cwd: "/repo", title: "Side", engineId: "claude" });

let count = 0;
let main = "";
beforeEach(() => {
  main = `main-${++count}`;
  useSideChatStore.setState({ links: {}, openings: {} });
  usePanesStore.getState().openAgentChat("/repo", { tabId: main });
});

describe("openSideChatBeside", () => {
  it("opens to the right of the main chat and reuses that pane for the next one", () => {
    const first = `${main}-a`;
    const second = `${main}-b`;
    expect(open(first, main)).toBe(true);
    const mainPane = place(main)!.panel.id;
    const sidePane = place(first)!.panel.id;
    expect(sidePane).not.toBe(mainPane);
    expect(place(first)!.tab.parentTabId).toBe(main);
    expect(usePanesStore.getState().activePaneId).toBe(sidePane);
    useSideChatStore.getState().link(first, { parentId: main, parentTitle: "", inheritedReply: "" });
    expect(open(second, main)).toBe(true);
    expect(place(second)!.panel.id).toBe(sidePane);
    expect(place(main)!.panel.id).toBe(mainPane);
  });

  it("opens in the workspace when the main chat lives in the right dock", () => {
    const id = `${main}-dock`;
    expect(open(id, "dock-chat-1")).toBe(true);
    expect(place(id)!.tab.parentTabId).toBeUndefined();
  });
});
