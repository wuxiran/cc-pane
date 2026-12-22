import "@/i18n";
import { render, screen } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { describe, expect, it, vi } from "vitest";
import AgentChatSection from "./AgentChatSection";
import { SettingsSearchProvider } from "./SettingsSearchContext";

const ACP_SWITCH = /Codex 始终使用 ACP 兼容模式|Always use ACP compatibility mode for Codex/i;

describe("AgentChatSection", () => {
  it("keeps the ACP transport switch behind a collapsed advanced disclosure", async () => {
    const user = userEvent.setup();
    const onChange = vi.fn();
    render(<AgentChatSection value={{ codexForceAcp: false }} onChange={onChange} />);

    expect(screen.queryByRole("switch", { name: ACP_SWITCH })).toBeNull();
    const disclosure = screen.getByRole("button", { name: /^(高级|Advanced)/ });
    expect(disclosure).toHaveAttribute("aria-expanded", "false");

    await user.click(disclosure);
    await user.click(screen.getByRole("switch", { name: ACP_SWITCH }));
    expect(onChange).toHaveBeenLastCalledWith({ codexForceAcp: true });
  });

  it("opens the disclosure automatically when a search matches the pane", () => {
    render(
      <SettingsSearchProvider value={{ query: "acp", matchedSectionIds: new Set(["agent-chat-root"]), highlightedSectionId: null }}>
        <AgentChatSection value={{ codexForceAcp: false }} onChange={vi.fn()} />
      </SettingsSearchProvider>,
    );
    expect(screen.getByRole("switch", { name: ACP_SWITCH })).toBeInTheDocument();
  });
});
