import "@/i18n";
import { act, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { TooltipProvider } from "@/components/ui/tooltip";
import { useAgentChatStore } from "@/stores/useAgentChatStore";
import type { Tab } from "@/types";
import AgentChatTabContent from "./AgentChatTabContent";
import ChatMarkdown from "./ChatMarkdown";
import { collectFindRanges } from "./chatFindDom";
import { buildFindPattern, collectFindTargets, searchTargets, totalMatches, type FindHit } from "./chatFindModel";
import { groupChatItems } from "./chatTurns";

vi.mock("@/stores/agentChatEvents", () => ({ ensureAgentChatListener: vi.fn(), dropAgentChatState: vi.fn() }));
vi.mock("./ChatSessionHeader", () => ({ default: () => null }));
vi.mock("./ChatSessionControls", () => ({ default: () => null }));
vi.mock("./ChatComposer", () => ({ default: () => <textarea data-testid="composer" /> }));
vi.mock("./ChatTimelineNavigation", () => ({ default: () => null }));

const CHAT = "find-chat";
const store = () => useAgentChatStore.getState();

class FakeHighlight {
  priority = 0;
  ranges: Range[];
  constructor(...ranges: Range[]) { this.ranges = ranges; }
}
const highlights = new Map<string, FakeHighlight>();
const highlighted = (name: string) => (highlights.get(name)?.ranges ?? []).map(String);

const rect = { top: 0, bottom: 0, left: 0, right: 0, width: 0, height: 0, x: 0, y: 0 } as DOMRect;

beforeEach(() => {
  highlights.clear();
  Object.defineProperty(navigator, "platform", { configurable: true, value: "MacIntel" });
  Object.defineProperty(Range.prototype, "getBoundingClientRect", { configurable: true, value: () => rect });
  vi.stubGlobal("CSS", { highlights });
  vi.stubGlobal("Highlight", FakeHighlight);
  useAgentChatStore.setState({ chats: {} });
  store().setSnapshot(CHAT, { chatId: CHAT, engineId: "codex", acpSessionId: "s", phase: "ready" });
});
afterEach(() => vi.unstubAllGlobals());

const renderChat = () => render(
  <TooltipProvider><AgentChatTabContent tab={{ id: CHAT, contentType: "agent-chat", projectPath: "/fixture" } as Tab} /></TooltipProvider>,
);

function find(query: string) {
  fireEvent.keyDown(screen.getByTestId("composer"), { key: "f", metaKey: true });
  const input = screen.getByRole("textbox", { name: "在对话中查找" });
  fireEvent.change(input, { target: { value: query } });
  return input;
}
const status = () => screen.getByRole("status").textContent;

describe("matching", () => {
  const search = (query: string) => {
    let hits: FindHit[] = [];
    searchTargets(collectFindTargets(groupChatItems(store().chats[CHAT].items)), buildFindPattern(query)!, (found) => { hits = found; });
    return hits;
  };

  it("counts the same matches in the source as in the rendered Markdown", () => {
    const source = [
      "# Alpha **al**pha", "", "alpha [link alpha](https://alpha.example) `alpha`", "soft", "break alpha", "",
      "- alpha", "- [ ] task alpha", "", "| alpha | b |", "|---|---|", "| 1 | alpha |", "", "```ts", "const alpha = 1;", "```",
      "", "<b>alpha</b> &amp; ALPHA",
    ].join("\n");
    store().appendStreamText(CHAT, "assistant", source);
    const { container } = render(<ChatMarkdown text={source} />);
    for (const query of ["alpha", "soft break", "alpha al", "& ALPHA", "link alpha alpha", "1", "<b>"]) {
      expect([query, totalMatches(search(query))]).toEqual([query, collectFindRanges([container], buildFindPattern(query)!).length]);
    }
    expect(totalMatches(search("alpha"))).toBeGreaterThan(9);
    expect(totalMatches(search("soft break"))).toBe(1);
  });

  it("ignores drawn fences and their buttons on both sides, but finds ordinary html code", async () => {
    const source = [
      "needle", "", "```mermaid", "graph TD; needle-->代码", "```", "",
      "```html-preview", "<p>needle</p>", "```", "", "```html", "<p>needle</p>", "```", "", "needle 代码",
    ].join("\n");
    store().appendStreamText(CHAT, "assistant", source);
    const { container } = render(<TooltipProvider><ChatMarkdown text={source} /></TooltipProvider>);
    const drawn = container.querySelector("[data-chat-find-skip]")!;
    drawn.innerHTML = "<svg><style>.needle{}</style><text>needle</text></svg>";
    const same = (query: string, expected: number) => {
      expect(totalMatches(search(query))).toBe(expected);
      expect(collectFindRanges([container], buildFindPattern(query)!)).toHaveLength(expected);
    };
    same("needle", 3);
    same("代码", 1);
    fireEvent.click(screen.getAllByRole("button", { name: "预览" }).slice(-1)[0]);
    same("needle", 3);
  });

  it("treats the query as plain text", () => {
    store().addUserMessage(CHAT, "a.b (c) [d] a+b s\\s C++ 你好");
    for (const query of ["a.b", "(c)", "[d]", "a+b", "s\\s", "c++", "你好"]) expect(totalMatches(search(query))).toBe(1);
    expect(totalMatches(search("a..b"))).toBe(0);
    expect(buildFindPattern("  ")).toBeNull();
  });
});

describe("find bar", () => {
  it("finds a match in a turn that is not rendered, renders it and steps through with Enter", async () => {
    store().addUserMessage(CHAT, "needle one");
    for (let index = 0; index < 80; index++) {
      store().appendStreamText(CHAT, "assistant", `Answer ${index}`);
      store().addUserMessage(CHAT, `Prompt ${index}`);
    }
    store().appendStreamText(CHAT, "assistant", "a **needle** and a needle");
    renderChat();
    expect(screen.queryByText("needle one")).toBeNull();

    const input = find("needle");
    expect(status()).toBe("3/3");
    fireEvent.keyDown(input, { key: "Enter" });
    expect(status()).toBe("1/3");
    expect(await screen.findByText("needle one")).toBeInTheDocument();
    await waitFor(() => expect(highlighted("agent-chat-find-active")).toEqual(["needle"]));
    expect(highlighted("agent-chat-find")).toHaveLength(2);
    fireEvent.keyDown(input, { key: "Enter", shiftKey: true });
    expect(status()).toBe("3/3");
  });

  it("opens a collapsed thought that holds the match", async () => {
    store().appendStreamText(CHAT, "thought", "hidden needle");
    store().appendStreamText(CHAT, "assistant", "done");
    renderChat();
    expect(screen.queryByText("hidden needle")).toBeNull();
    find("needle");
    expect(await screen.findByText("hidden needle")).toBeInTheDocument();
    await waitFor(() => expect(highlighted("agent-chat-find-active")).toEqual(["needle"]));
  });

  it("keeps the current match while a reply streams in", async () => {
    store().addUserMessage(CHAT, "needle");
    store().appendStreamText(CHAT, "assistant", "first needle");
    renderChat();
    const input = find("needle");
    fireEvent.keyDown(input, { key: "Enter" });
    expect(status()).toBe("1/2");
    act(() => store().appendStreamText(CHAT, "assistant", " and another needle"));
    await waitFor(() => expect(status()).toBe("1/3"));
    await waitFor(() => expect(highlighted("agent-chat-find")).toHaveLength(2));
  });

  it("Escape closes it, clears highlights and gives focus back", () => {
    store().addUserMessage(CHAT, "needle");
    renderChat();
    screen.getByTestId("composer").focus();
    const input = find("needle");
    expect(input).toHaveFocus();
    expect(highlights.size).toBe(1);
    fireEvent.keyDown(input, { key: "Escape" });
    expect(screen.queryByRole("search")).toBeNull();
    expect(highlights.size).toBe(0);
    expect(screen.getByTestId("composer")).toHaveFocus();
  });

  it("only reacts when this chat has focus", () => {
    store().addUserMessage(CHAT, "needle");
    renderChat();
    const press = () => fireEvent.keyDown(document.body, { key: "f", metaKey: true });
    press();
    expect(screen.queryByRole("search")).toBeNull();
    fireEvent.pointerDown(screen.getByText("needle"));
    fireEvent.keyDown(document.body, { key: "f", ctrlKey: true });
    expect(screen.queryByRole("search")).toBeNull();
    press();
    expect(screen.getByRole("search")).toBeInTheDocument();
  });

  it("outlines the block when the highlight API is missing", () => {
    vi.stubGlobal("CSS", {});
    store().addUserMessage(CHAT, "needle");
    renderChat();
    find("needle");
    expect(screen.getByText("needle")).toHaveAttribute("data-chat-find-active");
    find("nothing here");
    expect(status()).toBe("无结果");
    expect(screen.getByText("needle")).not.toHaveAttribute("data-chat-find-active");
  });
});
