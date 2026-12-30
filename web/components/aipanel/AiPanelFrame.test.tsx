import "@/i18n";
// @ts-expect-error 测试运行在 Node；前端 tsconfig 刻意不引入 @types/node。
import { createHash } from "node:crypto";
// @ts-expect-error 测试运行在 Node；前端 tsconfig 刻意不引入 @types/node。
import { readFileSync } from "node:fs";
import { render, screen, waitFor } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { aiPanelService } from "@/services/aiPanelService";
import type { AiPanel } from "@/types/aiPanel";
import AiPanelFrame, { AI_PANEL_BRIDGE, AI_PANEL_BRIDGE_HASH, buildAiPanelSrcDoc } from "./AiPanelFrame";

vi.mock("@/services/aiPanelService", () => ({
  aiPanelService: {
    recordEvent: vi.fn(() => Promise.resolve()),
  },
}));

function panel(overrides: Partial<AiPanel> = {}): AiPanel {
  return {
    panelId: "panel-1",
    title: "Progress",
    format: "html",
    content: '<button data-action="approve" data-payload=\'{"id":7}\'>Approve</button>',
    driverName: "Worker A",
    updatedAt: "2026-07-25T10:00:00Z",
    ...overrides,
  };
}

describe("AiPanelFrame", () => {
  beforeEach(() => {
    vi.mocked(aiPanelService.recordEvent).mockClear();
  });

  it("renders markdown through the existing GFM pipeline", () => {
    render(<AiPanelFrame panel={panel({ format: "markdown", content: "# Status\n\n| A | B |\n| - | - |\n| 1 | 2 |" })} />);

    expect(screen.getByRole("heading", { level: 1, name: "Status" })).toBeInTheDocument();
    expect(screen.getByRole("table")).toBeInTheDocument();
  });

  it("uses a strict sandbox and a srcdoc CSP that blocks external resources", () => {
    render(<AiPanelFrame panel={panel()} />);

    const iframe = screen.getByTitle("Progress");
    expect(iframe).toHaveAttribute("sandbox", "allow-scripts");
    expect(iframe.getAttribute("sandbox")).not.toContain("allow-same-origin");
    const srcDoc = iframe.getAttribute("srcdoc") ?? "";
    expect(srcDoc).toContain("default-src 'none'");
    expect(srcDoc).toContain("connect-src 'none'");
    expect(srcDoc).toContain("img-src data:");
    expect(srcDoc).toContain("data-action");
    expect(srcDoc).toContain("cc-panes:ai-panel-action");
  });

  it("accepts only matching opaque-origin iframe messages and records the action", async () => {
    render(<AiPanelFrame panel={panel()} />);
    const iframe = screen.getByTitle("Progress") as HTMLIFrameElement;
    const srcDoc = iframe.getAttribute("srcdoc") ?? "";
    const bridgeId = srcDoc.match(/data-bridge-id="([^"]+)"/)?.[1];
    expect(bridgeId).toBeTruthy();

    window.dispatchEvent(new MessageEvent("message", {
      source: iframe.contentWindow,
      origin: "null",
      data: {
        type: "cc-panes:ai-panel-action",
        bridgeId,
        action: "approve",
        payload: { id: 7 },
      },
    }));

    await waitFor(() => {
      expect(aiPanelService.recordEvent).toHaveBeenCalledWith(
        "panel-1",
        "approve",
        { id: 7 },
      );
    });

    window.dispatchEvent(new MessageEvent("message", {
      source: iframe.contentWindow,
      origin: "https://example.com",
      data: {
        type: "cc-panes:ai-panel-action",
        bridgeId,
        action: "reject",
      },
    }));
    expect(aiPanelService.recordEvent).toHaveBeenCalledTimes(1);
  });
});

describe("release content policy", () => {
  it("allows the fixed bridge script and inline styles inside the inherited CSP", () => {
    const hash = `'sha256-${createHash("sha256").update(AI_PANEL_BRIDGE).digest("base64")}'`;
    expect(AI_PANEL_BRIDGE_HASH).toBe(hash);
    const { security } = JSON.parse(readFileSync("src-tauri/tauri.conf.json", "utf8")).app;
    expect(security.csp).toContain(hash);
    // Tauri 否则会给 style-src 加 nonce，'unsafe-inline' 随之失效。
    expect(security.dangerousDisableAssetCspModification).toEqual(["style-src"]);
    expect(buildAiPanelSrcDoc("<p>x</p>", "b1")).toContain('<html data-bridge-id="b1">');
  });
});
