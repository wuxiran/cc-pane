import i18n from "@/i18n";
import { act, render, screen, within } from "@testing-library/react";
import type { PropsWithChildren } from "react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { ActiveTerminalContext } from "@/hooks/useActiveTerminalSession";
import { REDACTION_STATS_POLL_MS } from "@/hooks/useRedactionStats";
import { redactGatewayService } from "@/services/redactGatewayService";
import { useProvidersStore, useSettingsStore } from "@/stores";
import type { Provider } from "@/types";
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
    useProvidersStore.setState({ providers: [] });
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

  it("SSH / WSL / 其他 CLI 不发请求，但明确标出未脱敏及原因", async () => {
    setFeature(true);
    const ssh = render(<RedactionIndicator terminalContext={{ ...context, ssh: true }} />);
    const wsl = render(<RedactionIndicator terminalContext={{ ...context, wsl: true }} />);
    const gemini = render(<RedactionIndicator terminalContext={{ ...context, cliTool: "gemini" }} />);
    await flush();
    expect(getStats).not.toHaveBeenCalled();
    for (const [view, reason] of [[ssh, "remoteRuntime"], [wsl, "remoteRuntime"], [gemini, "unsupportedCli"]] as const) {
      const mark = within(view.container).getByTestId("redaction-gap-indicator");
      expect(mark).toHaveAttribute("data-reason", reason);
      expect(mark).toHaveTextContent(i18n.t("common:redactGateway.notRedacted"));
    }
    expect(gemini.container.textContent).toContain(i18n.t("common:redactGateway.gapReason.unsupportedCli"));
    expect(i18n.t("common:redactGateway.gapReason.unsupportedCli")).not.toContain("gapReason");
  });

  it("订阅登录账号标出 subscriptionLogin", async () => {
    setFeature(true);
    useProvidersStore.setState({
      providers: [{
        id: "relay",
        name: "Relay",
        providerType: "anthropic",
        isDefault: false,
        accounts: [{ id: "sub", name: "Sub", kind: "login" }],
        defaultAccountId: "sub",
      } as Provider],
    });
    render(<RedactionIndicator terminalContext={context} />);
    await flush();
    expect(getStats).not.toHaveBeenCalled();
    expect(screen.getByTestId("redaction-gap-indicator")).toHaveAttribute("data-reason", "subscriptionLogin");
  });

  it("本该走网关但后端没有路由时标出 notRouted", async () => {
    setFeature(true);
    getStats.mockResolvedValue(null);
    render(<RedactionIndicator terminalContext={context} />);
    await flush();
    expect(getStats).toHaveBeenCalledWith("pty-1");
    expect(screen.getByTestId("redaction-gap-indicator")).toHaveAttribute("data-reason", "notRouted");
  });

  it("开关关着时不标未脱敏", async () => {
    setFeature(false);
    const { container } = render(<RedactionIndicator terminalContext={{ ...context, ssh: true }} />);
    await flush();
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
