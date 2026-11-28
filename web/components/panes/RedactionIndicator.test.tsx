import "@/i18n";
import { act, render, screen } from "@testing-library/react";
import type { PropsWithChildren } from "react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { ActiveTerminalContext } from "@/hooks/useActiveTerminalSession";
import { REDACTION_STATS_POLL_MS } from "@/hooks/useRedactionStats";
import { redactGatewayService } from "@/services/redactGatewayService";
import { useSettingsStore } from "@/stores";
import { createTestSettings } from "@/test/utils/testData";
import RedactionIndicator from "./RedactionIndicator";

vi.mock("@/services/redactGatewayService", () => ({
  redactGatewayService: { getSessionStats: vi.fn() },
}));

vi.mock("@/components/ui/tooltip", () => ({
  Tooltip: ({ children }: PropsWithChildren) => <>{children}</>,
  TooltipTrigger: ({ children }: PropsWithChildren) => <>{children}</>,
  TooltipContent: ({ children }: PropsWithChildren) => <div>{children}</div>,
}));

const getStats = vi.mocked(redactGatewayService.getSessionStats);

const context = {
  sessionId: "pty-1",
  cliTool: "claude",
  ssh: false,
  providerId: "relay",
} as ActiveTerminalContext;

function setFeature(on: boolean) {
  const settings = createTestSettings();
  useSettingsStore.setState({ settings: { ...settings, privacy: { ...settings.privacy, redactGateway: on } } });
}

async function flush() {
  await act(async () => {
    await Promise.resolve();
  });
}

describe("RedactionIndicator", () => {
  beforeEach(() => {
    vi.useFakeTimers();
    getStats.mockReset();
  });
  afterEach(() => {
    vi.useRealTimers();
  });

  it("开关关着时不渲染也不发请求", async () => {
    setFeature(false);
    const { container } = render(<RedactionIndicator terminalContext={context} />);
    await flush();
    expect(container).toBeEmptyDOMElement();
    expect(getStats).not.toHaveBeenCalled();
  });

  it("SSH / 其他 CLI 不发请求", async () => {
    setFeature(true);
    render(<RedactionIndicator terminalContext={{ ...context, ssh: true }} />);
    render(<RedactionIndicator terminalContext={{ ...context, cliTool: "gemini" }} />);
    await flush();
    expect(getStats).not.toHaveBeenCalled();
  });

  it("会话不经网关时不渲染", async () => {
    setFeature(true);
    getStats.mockResolvedValue(null);
    const { container } = render(<RedactionIndicator terminalContext={context} />);
    await flush();
    expect(getStats).toHaveBeenCalledWith("pty-1");
    expect(container).toBeEmptyDOMElement();
  });

  it("走网关时显示不同密钥数与按种类明细，并定时刷新", async () => {
    setFeature(true);
    getStats.mockResolvedValue({
      distinct: 2,
      byKind: { openai_key: 1, anthropic_key: 1 },
      replacements: 9,
      requests: 5,
      passthrough: 1,
    });
    render(<RedactionIndicator terminalContext={context} />);
    await flush();
    expect(screen.getByTestId("redaction-indicator")).toHaveTextContent("2");
    expect(screen.getByTestId("redaction-kinds")).toHaveTextContent("anthropic_key1openai_key1");
    await act(async () => {
      vi.advanceTimersByTime(REDACTION_STATS_POLL_MS);
      await Promise.resolve();
    });
    expect(getStats).toHaveBeenCalledTimes(2);
  });
});
