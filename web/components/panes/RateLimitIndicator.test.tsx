import "@/i18n";
import i18n from "@/i18n";
import { render, screen } from "@testing-library/react";
import type { PropsWithChildren } from "react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { ActiveTerminalContext } from "@/hooks/useActiveTerminalSession";
import { useSessionCostStore } from "@/stores/useSessionCostStore";
import { CLAUDE_STATUSLINE_SOURCE, type RateLimitSnapshot } from "@/types/rateLimit";
import type { SessionCostSnapshot } from "@/types/sessionCost";
import RateLimitIndicator from "./RateLimitIndicator";

vi.mock("@/components/ui/tooltip", () => ({
  Tooltip: ({ children }: PropsWithChildren) => <>{children}</>,
  TooltipTrigger: ({ children }: PropsWithChildren) => <>{children}</>,
  TooltipContent: ({ children }: PropsWithChildren) => <div>{children}</div>,
}));

const NOW = Date.UTC(2026, 10, 9, 12, 0, 0);
const HOUR = 3_600_000;

const context = {
  sessionId: "pty-1",
  cliTool: "codex",
  ssh: false,
  providerId: null,
} as ActiveTerminalContext;

function seed(rateLimits: RateLimitSnapshot | null) {
  const snapshot: SessionCostSnapshot = {
    status: "ready",
    costUsd: 1,
    hasUnpricedUsage: false,
    inputTokens: 0,
    outputTokens: 0,
    cacheReadTokens: 0,
    cacheWriteTokens: 0,
    models: [],
    pricingAsOf: "2026-11-02",
    agentSessionId: "agent-1",
    observedAt: NOW,
    diagnosticCode: null,
    rateLimits,
  };
  useSessionCostStore.setState({
    sessions: new Map([["pty-1", { snapshot, loading: false, requestId: 1 }]]),
  });
}

const codex: RateLimitSnapshot = {
  source: "codex-session-log",
  windows: [
    { slot: "primary", usedPercent: 12.4, windowMinutes: 300, resetsAt: NOW + 3 * HOUR },
    { slot: "secondary", usedPercent: 81, windowMinutes: 10080, resetsAt: NOW + 50 * HOUR },
  ],
  planType: "pro",
  limitReachedType: null,
  observedAt: NOW - 60_000,
};

describe("RateLimitIndicator", () => {
  beforeEach(async () => {
    vi.useFakeTimers({ toFake: ["Date"] });
    vi.setSystemTime(NOW);
    await i18n.changeLanguage("en");
  });

  afterEach(() => {
    vi.useRealTimers();
    useSessionCostStore.setState({ sessions: new Map() });
  });

  it("shows each window and the reset countdown of the most used one", () => {
    seed(codex);
    render(<RateLimitIndicator terminalContext={context} />);
    const indicator = screen.getByTestId("rate-limit-indicator");
    expect(indicator.textContent).toBe("5h 12% · 7d 81% ↻2d2h");
    expect(indicator.style.color).toBe("var(--app-status-warning)");
    expect(screen.getAllByTestId("rate-limit-window")).toHaveLength(2);
    expect(screen.getByText("Weekly window")).toBeTruthy();
    expect(screen.getByText("81% used")).toBeTruthy();
  });

  it.each<[string, RateLimitSnapshot | null, Partial<ActiveTerminalContext>]>([
    // engines without a source must show no fake number
    ["there is no rate-limit data", null, {}],
    ["every window already reset", { ...codex, windows: [{ ...codex.windows[0], resetsAt: NOW - 1 }] }, {}],
    ["the session is SSH", codex, { ssh: true }],
  ])("renders nothing when %s", (_label, rateLimits, contextOverrides) => {
    seed(rateLimits);
    const { container } = render(
      <RateLimitIndicator terminalContext={{ ...context, ...contextOverrides } as ActiveTerminalContext} />,
    );
    expect(container.textContent).toBe("");
  });

  it("credits Claude Code's statusLine for Claude numbers", () => {
    seed({ ...codex, source: CLAUDE_STATUSLINE_SOURCE, planType: null });
    render(<RateLimitIndicator terminalContext={{ ...context, cliTool: "claude" } as ActiveTerminalContext} />);
    expect(screen.getByText(/Reported by Claude Code at/)).toBeTruthy();
    expect(screen.queryByText(/Reported by Codex/)).toBeNull();
  });

  it("flags a reached limit", () => {
    seed({ ...codex, limitReachedType: "primary" });
    render(<RateLimitIndicator terminalContext={context} />);
    expect(screen.getByTestId("rate-limit-indicator").style.color).toBe("var(--app-status-danger)");
    expect(screen.getByText(/Limit reached/)).toBeTruthy();
  });

  it("stops saying a Claude limit is reached once that window has reset", () => {
    const window = (slot: string, usedPercent: number, resetsAt: number) => (
      { slot, usedPercent, windowMinutes: slot === "primary" ? 300 : 10080, resetsAt }
    );
    const weekly = window("secondary", 30, Date.now() + 86_400_000);
    const claude = { ...codex, source: CLAUDE_STATUSLINE_SOURCE, planType: null, limitReachedType: "primary" };
    seed({ ...claude, windows: [window("primary", 100, Date.now() - 1000), weekly] });
    const view = render(<RateLimitIndicator terminalContext={context} />);
    expect(screen.queryByText(/Limit reached/)).toBeNull();
    view.unmount();
    seed({ ...claude, windows: [window("primary", 100, Date.now() + 60_000), weekly] });
    render(<RateLimitIndicator terminalContext={context} />);
    expect(screen.getByText(/Limit reached/)).toBeTruthy();
  });
});
