import "@/i18n";
import i18n from "i18next";
import { useRef } from "react";
import { act, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { acquireChatDraft, dropAgentChatDraft, useAgentChatDraftStore } from "@/stores/useAgentChatDraftStore";
import ChatSelectionToolbar from "./ChatSelectionToolbar";
import { startSideChat } from "./sideChat";
import { useTranscriptSelection } from "./useTranscriptSelection";

vi.mock("./sideChat", () => ({ startSideChat: vi.fn(async () => true) }));
const CHAT = "cite-chat";
const draftText = () => useAgentChatDraftStore.getState().drafts[CHAT]?.text;

function Composer() {
  const value = useAgentChatDraftStore((state) => state.drafts[CHAT]?.text ?? "");
  return <textarea data-pane-focus-target aria-label="composer" readOnly value={value} />;
}

function Harness({ onHandoff, onMenu, canCompose = true, compact = false }: {
  onHandoff?: (text: string) => void; onMenu?: (text: string) => void; canCompose?: boolean; compact?: boolean;
}) {
  const ref = useRef<HTMLDivElement | null>(null);
  const selection = useTranscriptSelection(ref);
  return <div className="agent-chat-shell" style={{ position: "relative" }}>
    <div ref={ref} data-testid="transcript"><p>Agent reply to hand off</p></div>
    <p data-testid="outside">Outside text</p>
    <button type="button" aria-haspopup="menu" onClick={() => onMenu?.(selection.captureForMenu())}>More</button>
    <ChatSelectionToolbar chatId={CHAT} cwd="/repo" anchor={selection.anchor} canCompose={canCompose} compact={compact}
      onDismiss={selection.dismiss} onHandoff={onHandoff} />
    <Composer />
  </div>;
}

function select(node: Node) {
  const range = document.createRange();
  range.selectNodeContents(node);
  const current = window.getSelection()!;
  current.removeAllRanges(); current.addRange(range);
}

async function settle() {
  fireEvent.mouseUp(document);
  await act(async () => { await new Promise((done) => setTimeout(done, 0)); });
}

beforeEach(async () => { await i18n.changeLanguage("en"); window.getSelection()?.removeAllRanges(); vi.clearAllMocks(); dropAgentChatDraft(CHAT); });

describe("transcript selection handoff", () => {
  it("floats a handoff action for text selected in the transcript", async () => {
    const onHandoff = vi.fn();
    render(<Harness onHandoff={onHandoff} />);
    select(screen.getByText("Agent reply to hand off"));
    await settle();
    fireEvent.click(screen.getByRole("button", { name: "Hand off to Codex desktop" }));
    expect(onHandoff).toHaveBeenCalledWith("Agent reply to hand off");
    expect(screen.queryByTestId("chat-selection-toolbar")).not.toBeInTheDocument();
  });

  it("ignores selections outside the transcript", async () => {
    render(<Harness onHandoff={vi.fn()} />);
    select(screen.getByTestId("outside"));
    await settle();
    expect(screen.queryByTestId("chat-selection-toolbar")).not.toBeInTheDocument();
  });

  it("keeps the selection captured when the menu trigger steals it", async () => {
    const onMenu = vi.fn();
    render(<Harness onHandoff={vi.fn()} onMenu={onMenu} />);
    select(screen.getByText("Agent reply to hand off"));
    const trigger = screen.getByRole("button", { name: "More" });
    fireEvent.pointerDown(trigger);
    window.getSelection()?.removeAllRanges();
    fireEvent.click(trigger);
    expect(onMenu).toHaveBeenCalledWith("Agent reply to hand off");
  });

  it("does not reuse a stale selection after clicking elsewhere", () => {
    const onMenu = vi.fn();
    render(<Harness onHandoff={vi.fn()} onMenu={onMenu} />);
    select(screen.getByText("Agent reply to hand off"));
    fireEvent.pointerDown(screen.getByTestId("outside"));
    window.getSelection()?.removeAllRanges();
    fireEvent.pointerDown(screen.getByRole("button", { name: "More" }));
    fireEvent.click(screen.getByRole("button", { name: "More" }));
    expect(onMenu).toHaveBeenCalledWith("");
  });

  it("cites the selection after the existing draft and focuses the composer", async () => {
    useAgentChatDraftStore.getState().setText(CHAT, acquireChatDraft(CHAT), "my note");
    render(<Harness compact />);
    expect(screen.queryByRole("toolbar")).toBeNull();
    select(screen.getByText("Agent reply to hand off"));
    await settle();
    expect(screen.queryByRole("button", { name: "Hand off to Codex desktop" })).toBeNull();
    fireEvent.click(screen.getByRole("button", { name: "Cite" }));
    expect(draftText()).toBe("my note\n\n> Agent reply to hand off\n\n");
    await waitFor(() => expect(screen.getByLabelText("composer")).toHaveFocus());
    expect(screen.queryByRole("toolbar")).toBeNull();
  });

  it("opens a side chat with the quote as an unsent draft", async () => {
    render(<Harness />);
    select(screen.getByText("Agent reply to hand off"));
    await settle();
    fireEvent.click(screen.getByRole("button", { name: "Ask in side chat" }));
    expect(startSideChat).toHaveBeenCalledExactlyOnceWith({ parentId: CHAT, cwd: "/repo", draft: "> Agent reply to hand off\n\n" });
    expect(draftText()).toBeUndefined();
  });

  it("stays available while the transcript auto-scrolls", async () => {
    render(<Harness />);
    select(screen.getByText("Agent reply to hand off"));
    await settle();
    fireEvent.scroll(screen.getByTestId("transcript"));
    expect(screen.getByRole("button", { name: "Cite" })).toBeInTheDocument();
  });

  it("offers only the Codex action after the session ended", async () => {
    render(<Harness canCompose={false} onHandoff={vi.fn()} />);
    select(screen.getByText("Agent reply to hand off"));
    await settle();
    expect(screen.queryByRole("button", { name: "Cite" })).toBeNull();
    expect(screen.getByRole("button", { name: "Hand off to Codex desktop" })).toBeInTheDocument();
  });
});
