import "@/i18n";
import "@/stores"; // 先完整初始化 stores barrel，避开 services ↔ stores 的循环导入
import "@/i18n/newTabPageResources";
import i18n from "i18next";
import { render, screen, within } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";
import type { LaunchProfile } from "@/types";
import { listCliTools } from "@/services/cliToolService";
import { useLaunchProfilesStore } from "@/stores/useLaunchProfilesStore";
import { historyService, type LaunchRecord } from "@/services";
import { agentChatService } from "@/services/agentChatService";
import NewTabStartSection, { defaultProfileYolo } from "./NewTabStartSection";
import { resetLaunchUsageCacheForTests } from "./newTabStartOrder";

vi.mock("@/services/cliToolService", () => ({ listCliTools: vi.fn() }));

const profile = (id: string, targetTools: string[], yoloMode: boolean, isDefault: boolean) =>
  ({ id, name: id, targetTools, yoloMode, isDefault }) as unknown as LaunchProfile;

beforeEach(async () => {
  await i18n.changeLanguage("en");
  resetLaunchUsageCacheForTests();
  vi.restoreAllMocks();
  vi.spyOn(historyService, "list").mockResolvedValue([]);
  vi.spyOn(agentChatService, "listHistory").mockResolvedValue([]);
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

  it("orders the start buttons by launch frequency and keeps More last", async () => {
    const now = new Date().toISOString();
    vi.mocked(historyService.list).mockResolvedValue([
      { cliTool: "codex", launchedAt: now, projectPath: "/p" },
      { cliTool: "codex", launchedAt: now, projectPath: "/p" },
      { cliTool: "none", launchedAt: now, projectPath: "/p" },
    ] as LaunchRecord[]);
    render(<NewTabStartSection projectPath="/p" onLaunchCli={vi.fn()} onTerminal={vi.fn()} onAgentChat={vi.fn()} onMore={vi.fn()} />);
    await screen.findByRole("button", { name: /Codex/ });
    await vi.waitFor(() => {
      const labels = screen.getAllByRole("button").map((button) => button.getAttribute("aria-label"));
      expect(labels).toEqual(["Codex CLI", "Terminal", "Claude Code", "Agent Chat", "More launch options"]);
    });
  });
});
