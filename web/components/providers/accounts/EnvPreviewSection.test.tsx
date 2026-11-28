import "@/i18n";
import { act, render, screen } from "@testing-library/react";
import type { PropsWithChildren } from "react";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { SENSITIVE_MASK } from "@/lib/sensitiveText";
import { providerService } from "@/services/providerService";
import { useSettingsStore } from "@/stores";
import { createTestSettings } from "@/test/utils/testData";
import { DEFAULT_PRIVACY_SETTINGS } from "@/types/settings";
import EnvPreviewSection from "./EnvPreviewSection";

vi.mock("@/services/providerService", () => ({
  providerService: { previewProviderEnv: vi.fn() },
}));
vi.mock("@/hooks/useCliTools", () => ({
  useCliTools: () => ({ tools: [], loading: false }),
}));
vi.mock("@/components/ui/IconTooltipButton", () => ({
  IconTooltipButton: ({ children }: PropsWithChildren) => <button type="button">{children}</button>,
}));

const preview = vi.mocked(providerService.previewProviderEnv);

function renderPreview() {
  return render(
    <EnvPreviewSection
      providerId="relay"
      providerType="proxy"
      accounts={[]}
      defaultAccountId={null}
      dirty={false}
    />,
  );
}

describe("EnvPreviewSection 脱敏网关徽章", () => {
  beforeEach(() => {
    preview.mockReset();
    preview.mockResolvedValue([
      {
        name: "ANTHROPIC_BASE_URL",
        value: "http://127.0.0.1:<port>/<route>",
        sensitive: false,
        layer: "generated",
        overridesGenerated: false,
        redactGatewayUpstream: "https://secret-relay.example.com/api",
      },
    ]);
  });

  it("显示经网关与原上游", async () => {
    useSettingsStore.setState({ settings: createTestSettings() });
    renderPreview();
    await act(async () => { await Promise.resolve(); });
    expect(screen.getByTestId("provider-env-preview-redact-gateway").textContent).toContain("secret-relay.example.com");
  });

  it("截图隐藏账号：原上游的域名打码，原文不进 DOM", async () => {
    useSettingsStore.setState({
      settings: createTestSettings({ privacy: { ...DEFAULT_PRIVACY_SETTINGS, hideAccounts: true } }),
    });
    const { container } = renderPreview();
    await act(async () => { await Promise.resolve(); });
    const badge = screen.getByTestId("provider-env-preview-redact-gateway");
    expect(badge.textContent).toContain(SENSITIVE_MASK);
    expect(container.innerHTML).not.toContain("secret-relay.example.com");
  });
});
