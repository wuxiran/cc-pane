import i18n from "@/i18n";
import type { ComponentProps } from "react";
import { render, screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { toast } from "@/components/ui/toast";
import { open } from "@tauri-apps/plugin-dialog";
import { settingsService } from "@/services";
import { isTauriRuntime } from "@/services/runtime";
import { useDialogStore, useSettingsStore } from "@/stores";
import { useCliTools } from "@/hooks/useCliTools";
import type { DataDirInfo, GeneralSettings } from "@/types";
import GeneralSection from "./GeneralSection";
import AdvancedOptionsSection from "./AdvancedOptionsSection";
import AiToolDefaultsSection from "./AiToolDefaultsSection";
import OnboardingRestartSection from "./OnboardingRestartSection";

vi.mock("@/services/runtime", () => ({
  isTauriRuntime: vi.fn(() => true),
  isWebRuntime: vi.fn(() => false),
  invokeIfTauri: vi.fn(async () => undefined),
  listenIfTauri: vi.fn(async () => () => {}),
  listenWebviewIfTauri: vi.fn(async () => () => {}),
  getCurrentWindowIfTauri: vi.fn(() => null),
  logErrorSafe: vi.fn(),
  logInfoSafe: vi.fn(),
}));

vi.mock("@/services/settingsService", () => ({
  settingsService: {
    getDataDirInfo: vi.fn(),
    migrateDataDir: vi.fn(),
  },
}));

vi.mock("@/services/environmentService", () => ({
  egoBrowserStatus: vi.fn(() => Promise.resolve({ installed: false, version: null })),
}));
vi.mock("@/hooks/useCliTools", () => ({
  useCliTools: vi.fn(),
}));

vi.mock("@tauri-apps/plugin-dialog", () => ({
  open: vi.fn(),
  ask: vi.fn(async (message: string) => Boolean(window.confirm(message))),
}));

vi.mock("@/components/ui/toast", () => ({
  toast: {
    error: vi.fn(),
    success: vi.fn(),
    info: vi.fn(),
  },
}));

const dataDirInfo: DataDirInfo = {
  currentPath: "C:/Users/dev/.cc-panes",
  defaultPath: "C:/Users/dev/.cc-panes",
  isDefault: true,
  sizeBytes: 1024 * 1024,
};

function createValue(overrides: Partial<GeneralSettings> = {}): GeneralSettings {
  return {
    closeToTray: true,
    autoStart: false,
    language: "zh-CN",
    dataDir: null,
    searchScope: "Workspace",
    onboardingCompleted: true,
    defaultCliTool: "claude",
    launchFavorites: [],
    hideNonFavoriteLaunchActions: false,
    disableWslUsageScan: false,
    showSystemResources: true,
    trayShowSessionStatus: true,
    trayMaxPendingEntries: 5,
    trayTooltipSummary: true,
    trayConfirmQuit: true,
    ...overrides,
  };
}

const loadSettingsMock = vi.fn(async () => {});
const openOnboardingMock = vi.fn();

describe("GeneralSection", () => {
  beforeEach(() => {
    vi.clearAllMocks();
    vi.mocked(isTauriRuntime).mockReturnValue(true);
    vi.mocked(settingsService.getDataDirInfo).mockResolvedValue(dataDirInfo);
    vi.mocked(useCliTools).mockReturnValue({
      tools: [
        { id: "claude", displayName: "Claude Code", executable: "claude", installed: true } as never,
        { id: "codex", displayName: "Codex CLI", executable: "codex", installed: true } as never,
      ],
      loading: false,
      refresh: vi.fn(),
      getToolById: vi.fn(),
      installedTools: [],
    });
    useSettingsStore.setState({ loadSettings: loadSettingsMock });
    useDialogStore.setState({ openOnboarding: openOnboardingMock });
  });

  afterEach(() => {
    vi.restoreAllMocks();
  });

  it.each<[RegExp, Partial<GeneralSettings>]>([
    [/关闭窗口时最小化到托盘|Minimize to tray on close/i, { closeToTray: false }],
    [/开机自动启动|Open at login/i, { autoStart: true }],
    [/托盘菜单显示会话状态|Show session status in tray menu/i, { trayShowSessionStatus: false }],
    [/托盘悬停提示显示状态摘要|Show status summary in tray tooltip/i, { trayTooltipSummary: false }],
    [/退出前确认|Confirm before quitting/i, { trayConfirmQuit: false }],
  ])("toggles the %s switch into settings.general", async (name, expected) => {
    const user = userEvent.setup();
    const onChange = vi.fn();
    render(<GeneralSection value={createValue()} onChange={onChange} />);

    await user.click(screen.getByRole("switch", { name }));

    expect(onChange).toHaveBeenLastCalledWith(expect.objectContaining(expected));
  });

  type ToggleCallback = (enabled: boolean) => void;
  it.each<[string, RegExp, (cb: ToggleCallback) => Partial<ComponentProps<typeof GeneralSection>>]>([
    ["localHistoryEnabled", /本地历史（自动保存文件快照）|Local history \(automatic file snapshots\)/i,
      (cb) => ({ localHistoryEnabled: true, onLocalHistoryEnabledChange: cb })],
    ["updateNotifyEnabled", /有新版本时提示|Notify me about new versions/i,
      (cb) => ({ updateNotifyEnabled: true, onUpdateNotifyEnabledChange: cb })],
    ["featureTipsEnabled", /功能提示|Feature tips/i,
      (cb) => ({ featureTipsEnabled: true, onFeatureTipsEnabledChange: cb })],
  ])("routes the %s switch to its own callback, not settings.general", async (_prop, name, props) => {
    const user = userEvent.setup();
    const onChange = vi.fn();
    const onToggle = vi.fn<ToggleCallback>();
    render(<GeneralSection value={createValue()} onChange={onChange} {...props(onToggle)} />);

    await user.click(screen.getByRole("switch", { name }));

    expect(onToggle).toHaveBeenCalledWith(false);
    expect(onChange).not.toHaveBeenCalled();
  });

  it("emits language changes and keeps only the basics on 常规", async () => {
    const user = userEvent.setup();
    const onChange = vi.fn();
    render(<GeneralSection value={createValue()} onChange={onChange} />);

    // 按 aria-label 定位，新增下拉（如托盘条数）不影响既有断言
    await user.click(screen.getByRole("combobox", { name: /^语言$|^Language$/i }));
    await user.click(screen.getByRole("option", { name: "English" }));
    expect(onChange).toHaveBeenLastCalledWith(expect.objectContaining({ language: "en" }));

    // 已搬走的行：默认 CLI / Agent 浏览器 → AI 工具；系统资源 → 终端；记忆库 / WSL → 性能；新手引导 → 关于
    expect(screen.queryByRole("combobox", { name: /默认 AI 工具|Default AI tool/i })).toBeNull();
    expect(screen.queryByTestId("agent-browser-setting")).toBeNull();
    expect(screen.queryByRole("switch", { name: /状态栏显示系统资源|Show system resources/i })).toBeNull();
    expect(document.getElementById("general-memory-db-path")).toBeNull();
    expect(document.getElementById("general-disable-wsl-usage-scan")).toBeNull();
    expect(screen.queryByRole("button", { name: /重新查看新手引导|onboarding/i })).toBeNull();
  });

  it("lists CLI tools from the hook on the AI tool defaults pane", async () => {
    const user = userEvent.setup();
    const onChange = vi.fn();
    render(<AiToolDefaultsSection value={createValue()} onChange={onChange} />);

    expect(screen.getByTestId("agent-browser-setting")).toBeInTheDocument();
    await user.click(screen.getByRole("combobox", { name: /默认 AI 工具|Default AI tool/i }));
    expect(screen.getByRole("option", { name: "Codex CLI" })).toBeInTheDocument();
    await user.click(screen.getByRole("option", { name: "Codex CLI" }));
    expect(onChange).toHaveBeenLastCalledWith(expect.objectContaining({ defaultCliTool: "codex" }));
  });

  it("shows a warning hint only when full-disk search is selected", async () => {
    const user = userEvent.setup();
    const onChange = vi.fn();
    const { rerender } = render(<GeneralSection value={createValue()} onChange={onChange} />);

    await user.click(screen.getByRole("combobox", { name: /搜索范围|Search scope/i }));
    await user.click(screen.getByRole("option", { name: /全盘|Full disk/i }));
    expect(onChange).toHaveBeenLastCalledWith(expect.objectContaining({ searchScope: "FullDisk" }));

    const hint = i18n.t("settings:searchScopeFullDiskHint");
    expect(screen.queryByText(hint)).not.toBeInTheDocument();
    rerender(<GeneralSection value={createValue({ searchScope: "FullDisk" })} onChange={onChange} />);
    expect(screen.getByText(hint)).toBeInTheDocument();
  });

  it("loads and displays the data directory in desktop runtime", async () => {
    render(<GeneralSection value={createValue()} onChange={vi.fn()} />);

    expect(await screen.findByText("C:/Users/dev/.cc-panes")).toBeInTheDocument();
  });

  it("skips the data directory block outside the desktop runtime", () => {
    vi.mocked(isTauriRuntime).mockReturnValue(false);
    render(<GeneralSection value={createValue()} onChange={vi.fn()} />);

    expect(settingsService.getDataDirInfo).not.toHaveBeenCalled();
    expect(screen.queryByText("C:/Users/dev/.cc-panes")).not.toBeInTheDocument();
  });

  it("migrates the data directory after browsing and confirming", async () => {
    const user = userEvent.setup();
    const onChange = vi.fn();
    vi.mocked(open).mockResolvedValue("D:/new-data-dir");
    vi.mocked(settingsService.migrateDataDir).mockResolvedValue(undefined as never);
    vi.spyOn(window, "confirm").mockReturnValue(true);
    render(<GeneralSection value={createValue()} onChange={onChange} />);
    await screen.findByText("C:/Users/dev/.cc-panes");

    await user.click(screen.getByRole("button", { name: /浏览|Browse/i }));

    await waitFor(() =>
      expect(settingsService.migrateDataDir).toHaveBeenCalledWith("D:/new-data-dir"),
    );
    expect(onChange).toHaveBeenCalledWith(expect.objectContaining({ dataDir: "D:/new-data-dir" }));
    expect(loadSettingsMock).toHaveBeenCalled();
    expect(toast.success).toHaveBeenCalled();
  });

  it("does nothing when the migration confirm dialog is declined", async () => {
    const user = userEvent.setup();
    vi.mocked(open).mockResolvedValue("D:/new-data-dir");
    vi.spyOn(window, "confirm").mockReturnValue(false);
    render(<GeneralSection value={createValue()} onChange={vi.fn()} />);
    await screen.findByText("C:/Users/dev/.cc-panes");

    await user.click(screen.getByRole("button", { name: /浏览|Browse/i }));

    await waitFor(() => expect(window.confirm).toHaveBeenCalled());
    expect(settingsService.migrateDataDir).not.toHaveBeenCalled();
  });

  it("informs instead of migrating when the same directory is picked", async () => {
    const user = userEvent.setup();
    vi.mocked(open).mockResolvedValue(dataDirInfo.currentPath);
    render(<GeneralSection value={createValue()} onChange={vi.fn()} />);
    await screen.findByText("C:/Users/dev/.cc-panes");

    await user.click(screen.getByRole("button", { name: /浏览|Browse/i }));

    await waitFor(() => expect(toast.info).toHaveBeenCalled());
    expect(settingsService.migrateDataDir).not.toHaveBeenCalled();
  });

  it("edits memory DB path and WSL scan on the advanced options pane", async () => {
    const user = userEvent.setup();
    const onChange = vi.fn();
    render(<AdvancedOptionsSection value={createValue()} onChange={onChange} />);

    await user.click(document.getElementById("general-disable-wsl-usage-scan")!);
    expect(onChange).toHaveBeenLastCalledWith(expect.objectContaining({ disableWslUsageScan: true }));
    await user.type(document.getElementById("general-memory-db-path")!, "x");
    expect(onChange).toHaveBeenLastCalledWith(expect.objectContaining({ memoryDbPath: "x" }));
  });

  it("restarts onboarding by resetting the flag and opening the dialog", async () => {
    const user = userEvent.setup();
    const onChange = vi.fn();
    render(<OnboardingRestartSection value={createValue()} onChange={onChange} />);

    await user.click(screen.getByRole("button"));

    expect(onChange).toHaveBeenCalledWith(expect.objectContaining({ onboardingCompleted: false }));
    expect(openOnboardingMock).toHaveBeenCalled();
  });

  it("resets a customized data dir via a keyboard-operable button", async () => {
    const user = userEvent.setup();
    const onChange = vi.fn();
    vi.mocked(settingsService.getDataDirInfo).mockResolvedValue({
      ...dataDirInfo,
      currentPath: "D:/custom-dir",
      isDefault: false,
    });
    vi.mocked(settingsService.migrateDataDir).mockResolvedValue(undefined as never);
    vi.spyOn(window, "confirm").mockReturnValue(true);
    render(<GeneralSection value={createValue({ dataDir: "D:/custom-dir" })} onChange={onChange} />);
    await screen.findByText("D:/custom-dir");

    const resetButton = screen.getByRole("button", { name: /恢复默认|Reset/i });
    resetButton.focus();
    expect(resetButton).toHaveFocus();
    await user.keyboard("{Enter}");

    await waitFor(() =>
      expect(settingsService.migrateDataDir).toHaveBeenCalledWith(dataDirInfo.defaultPath),
    );
    expect(onChange).toHaveBeenCalledWith(expect.objectContaining({ dataDir: null }));
  });

  describe("系统托盘设置区", () => {
    it("changes trayMaxPendingEntries as a number within the 1-10 option range", async () => {
      const user = userEvent.setup();
      const onChange = vi.fn();
      render(<GeneralSection value={createValue()} onChange={onChange} />);

      await user.click(
        screen.getByRole("combobox", { name: /待处理会话最多显示条数|Max pending sessions shown/i }),
      );
      const options = screen.getAllByRole("option");
      expect(options).toHaveLength(10);
      await user.click(screen.getByRole("option", { name: "8" }));

      expect(onChange).toHaveBeenLastCalledWith(
        expect.objectContaining({ trayMaxPendingEntries: 8 }),
      );
    });

    it("falls back to defaults for legacy settings without tray fields", () => {
      const legacyValue: Record<string, unknown> = { ...createValue() };
      delete legacyValue.trayShowSessionStatus;
      delete legacyValue.trayMaxPendingEntries;
      delete legacyValue.trayTooltipSummary;
      delete legacyValue.trayConfirmQuit;

      render(<GeneralSection value={legacyValue as unknown as GeneralSettings} onChange={vi.fn()} />);

      expect(
        screen.getByRole("switch", { name: /托盘菜单显示会话状态|Show session status in tray menu/i }),
      ).toBeChecked();
      expect(
        screen.getByRole("combobox", { name: /待处理会话最多显示条数|Max pending sessions shown/i }),
      ).toHaveTextContent("5");
      expect(
        screen.getByRole("switch", { name: /托盘悬停提示显示状态摘要|Show status summary in tray tooltip/i }),
      ).toBeChecked();
      expect(
        screen.getByRole("switch", { name: /退出前确认|Confirm before quitting/i }),
      ).toBeChecked();
    });

    it("marks the tray subsection as the general-tray scroll target", () => {
      const { container } = render(<GeneralSection value={createValue()} onChange={vi.fn()} />);

      expect(
        container.querySelector('[data-settings-section="general-tray"]'),
      ).not.toBeNull();
    });
  });
});
