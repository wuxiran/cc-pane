import "@/i18n";
import "@/stores"; // 先完整初始化 stores barrel，避开 services ↔ stores 的循环导入
import "@/i18n/newTabPageResources";
import i18n from "i18next";
import { render, screen, within } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";
import type { LaunchProfile } from "@/types";
import { listCliTools } from "@/services/cliToolService";
import { useLaunchProfilesStore } from "@/stores/useLaunchProfilesStore";
import NewTabStartSection, { defaultProfileYolo } from "./NewTabStartSection";

vi.mock("@/services/cliToolService", () => ({ listCliTools: vi.fn() }));

const profile = (id: string, targetTools: string[], yoloMode: boolean, isDefault: boolean) =>
  ({ id, name: id, targetTools, yoloMode, isDefault }) as unknown as LaunchProfile;

beforeEach(async () => {
  await i18n.changeLanguage("en");
  vi.mocked(listCliTools).mockResolvedValue([
    { id: "claude", installed: true }, { id: "codex", installed: true },
  ] as Awaited<ReturnType<typeof listCliTools>>);
});

describe("defaultProfileYolo", () => {
  it("follows the first default profile that targets the CLI", () => {
    const profiles = [
      profile("claude-yolo", ["claude"], true, false),
      profile("claude-default", ["claude"], false, true),
      profile("codex-default", ["codex"], true, true),
    ];
    expect(defaultProfileYolo(profiles, "claude")).toBe(false);
    expect(defaultProfileYolo(profiles, "codex")).toBe(true);
    expect(defaultProfileYolo(profiles, "gemini")).toBe(false);
    expect(defaultProfileYolo([profile("any", [], true, true)], "gemini")).toBe(true);
  });
});

describe("NewTabStartSection", () => {
  it("shows a YOLO badge only on CLIs whose default profile runs YOLO", async () => {
    useLaunchProfilesStore.setState({
      profiles: [profile("codex-default", ["codex"], true, true), profile("claude-default", ["claude"], false, true)],
      loaded: true,
    });
    render(<NewTabStartSection onLaunchCli={vi.fn()} onTerminal={vi.fn()} onAgentChat={vi.fn()} onMore={vi.fn()} />);
    const codex = await screen.findByRole("button", { name: /Codex/ });
    expect(within(codex).getByTestId("new-tab-yolo-badge")).toHaveTextContent("YOLO");
    const claude = screen.getByRole("button", { name: "Claude Code" });
    expect(within(claude).queryByTestId("new-tab-yolo-badge")).toBeNull();
  });
});
