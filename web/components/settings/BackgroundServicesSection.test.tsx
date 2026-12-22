import i18n from "@/i18n";
import { act, render, screen } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { settingsService } from "@/services";
import { isTauriRuntime } from "@/services/runtime";
import { useOrchestratorStatus } from "@/hooks/useOrchestratorStatus";
import { useSettingsStore } from "@/stores";
import type { AppSettings, OrchestratorStatus, WebAccessSettings } from "@/types";
import BackgroundServicesSection from "./BackgroundServicesSection";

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

vi.mock("@/services/deviceService", () => ({
  getLocalDeviceInfo: vi.fn(async () => ({ hostname: "测试的MacBook Pro", os: "macOS 15.5", version: "9.9.9" })),
  listDeviceAccess: vi.fn(async () => []),
  startDevicePairing: vi.fn(),
  cancelDevicePairing: vi.fn(async () => undefined),
  revokeDeviceAccess: vi.fn(async () => undefined),
}));

// Tailscale 凭证管理区块一挂载就读钥匙串状态（桌面命令），这里给个「什么都没存」的回应
vi.mock("@/services/accessService", async (importOriginal) => ({
  ...(await importOriginal<typeof import("@/services/accessService")>()),
  getTailscaleCredentialStatus: vi.fn(async () => ({ keychainAvailable: true, authKeySaved: false, apiTokenSaved: false })),
}));

vi.mock("@/services/updaterService", () => ({
  checkUpdateSilent: vi.fn(async () => undefined),
  checkForAppUpdates: vi.fn(async () => undefined),
}));

vi.mock("@tauri-apps/api/app", () => ({
  getVersion: vi.fn(async () => "9.9.9"),
}));

vi.mock("@/hooks/useOrchestratorStatus", () => ({
  useOrchestratorStatus: vi.fn(() => null),
}));

vi.mock("@/services/settingsService", () => ({
  settingsService: {
    getWebAccessStatus: vi.fn(),
    setWebAccessPassword: vi.fn(),
    startWebAccess: vi.fn(),
    stopWebAccess: vi.fn(),
    restartWebAccess: vi.fn(),
    openWebAccess: vi.fn(),
  },
}));

vi.mock("@/components/ui/toast", () => ({
  toast: {
    error: vi.fn(),
    success: vi.fn(),
  },
}));

function createValue(overrides: Partial<WebAccessSettings> = {}): WebAccessSettings {
  return {
    enabled: false,
    autoOpen: false,
    port: 18080,
    allowLan: false,
    ipWhitelist: [],
    authEnabled: false,
    username: "admin",
    passwordSalt: null,
    passwordHash: null,
    lockOnIdleMinutes: 30,
    remoteReadOnly: false,
    remoteAuthenticatedWrite: false,
    ...overrides,
  };
}

const loadSettingsMock = vi.fn(async () => {});

describe("BackgroundServicesSection", () => {
  beforeEach(async () => {
    vi.clearAllMocks();
    await i18n.changeLanguage("zh-CN");
    vi.mocked(useOrchestratorStatus).mockReturnValue(null);
    vi.mocked(isTauriRuntime).mockReturnValue(true);
    useSettingsStore.setState({
      settings: { webAccess: createValue() } as AppSettings,
      loadSettings: loadSettingsMock,
    });
  });

  it("edits background settings only on the desktop", async () => {
    const user = userEvent.setup();
    const orchestrator = { bindMode: "loopback" as const, allowMcpYoloProfiles: false, followAgentLaunch: false };
    const onChange = vi.fn();
    const view = render(<BackgroundServicesSection value={orchestrator} onChange={onChange} />);
    await user.click(screen.getByRole("switch", { name: "允许远程审批" }));
    expect(onChange).toHaveBeenCalledWith({ ...orchestrator, background: { remoteApproval: true } });
    expect(settingsService.startWebAccess).not.toHaveBeenCalled();
    vi.mocked(isTauriRuntime).mockReturnValue(false);
    view.rerender(<BackgroundServicesSection value={orchestrator} onChange={onChange} />);
    expect(screen.queryByRole("switch", { name: "允许远程审批" })).not.toBeInTheDocument();
    expect(screen.queryByRole("heading", { name: "后台能力" })).not.toBeInTheDocument();
    expect(screen.queryByRole("combobox", { name: "编排宿主" })).not.toBeInTheDocument();
  });

  it("keeps the desktop default and preserves unrelated settings when opting in to a host", async () => {
    const user = userEvent.setup();
    const change = vi.fn();
    const config = { bindMode: "loopback" as const, allowMcpYoloProfiles: false, followAgentLaunch: true };
    const view = render(<BackgroundServicesSection value={config} onChange={change} />);
    await act(async () => {});
    const host = () => screen.getByRole("combobox", { name: "编排宿主" });
    expect(host()).toHaveTextContent("桌面端");
    expect(change).not.toHaveBeenCalled();
    await user.click(host());
    await user.click(await screen.findByRole("option", { name: "自动（预览）" }));
    expect(change).toHaveBeenCalledWith({ ...config, host: "auto" });

    vi.mocked(useOrchestratorStatus).mockReturnValue({
      host: "daemon", coordinated: true, epoch: 7, port: 57001, bind: null,
      lifecycle: "ready", attempt: null, lastError: null, nextRetryAt: null,
    });
    view.rerender(<BackgroundServicesSection value={{ ...config, host: "auto" }} onChange={change} />);
    expect(screen.getByText("本地后台服务 · 端口 57001")).toBeInTheDocument();
    await user.click(host());
    await user.click(await screen.findByRole("option", { name: "桌面端" }));
    expect(change).toHaveBeenLastCalledWith({ ...config, host: "desktop" });
  });

  it("shows orchestrator lifecycle, retry timing, and the last bind error", async () => {
    vi.mocked(useOrchestratorStatus).mockReturnValue({
      port: null,
      bind: { host: "127.0.0.1", mode: "auto", reason: "test" },
      lifecycle: "binding",
      attempt: 2,
      lastError: "port occupied",
      nextRetryAt: Date.now() + 1_000,
    } satisfies OrchestratorStatus);

    render(
      <BackgroundServicesSection value={{ bindMode: "auto", allowMcpYoloProfiles: false, followAgentLaunch: false }} onChange={vi.fn()} />,
    );
    await act(async () => {});

    expect(screen.getByText(/运行状态：正在绑定/)).toBeInTheDocument();
    expect(screen.getByText(/第 2 次绑定/)).toBeInTheDocument();
    expect(screen.getByText(/最近错误：port occupied/)).toBeInTheDocument();
  });

  it("renders the MCP YOLO risk copy in both languages and updates the permission", async () => {
    const user = userEvent.setup();
    const onOrchestratorChange = vi.fn();
    const { rerender } = render(
      <BackgroundServicesSection value={{ bindMode: "auto", allowMcpYoloProfiles: false, followAgentLaunch: false }} onChange={onOrchestratorChange} />,
    );
    await act(async () => {});

    const yoloSwitch = screen.getByRole("switch", { name: "允许 agent 管理 YOLO 启动配置" });
    expect(screen.getByText(/--dangerously-skip-permissions/)).toBeInTheDocument();
    await user.click(yoloSwitch);
    expect(onOrchestratorChange).toHaveBeenCalledWith({
      bindMode: "auto",
      allowMcpYoloProfiles: true,
      followAgentLaunch: false,
    });

    await act(async () => {
      await i18n.changeLanguage("en");
    });
    rerender(
      <BackgroundServicesSection value={{ bindMode: "auto", allowMcpYoloProfiles: false, followAgentLaunch: false }} onChange={onOrchestratorChange} />,
    );
    expect(screen.getByText("Allow agents to manage YOLO launch profiles")).toBeInTheDocument();
    expect(screen.getByText(/--dangerously-skip-permissions/)).toBeInTheDocument();
  });
  it("toggles follow-agent-launch through its switch", async () => {
    const user = userEvent.setup();
    const onOrchestratorChange = vi.fn();
    render(
      <BackgroundServicesSection value={{ bindMode: "auto", allowMcpYoloProfiles: false, followAgentLaunch: false }} onChange={onOrchestratorChange} />,
    );
    await act(async () => {});

    await user.click(screen.getByRole("switch", { name: i18n.t("settings:followAgentLaunch") }));
    expect(onOrchestratorChange).toHaveBeenCalledWith({
      bindMode: "auto",
      allowMcpYoloProfiles: false,
      followAgentLaunch: true,
    });
  });

  it("toggles allow-remote-callers through its switch, off by default", async () => {
    const user = userEvent.setup();
    const onOrchestratorChange = vi.fn();
    render(
      <BackgroundServicesSection value={{ bindMode: "auto", allowMcpYoloProfiles: false, followAgentLaunch: false }} onChange={onOrchestratorChange} />,
    );
    await act(async () => {});

    const toggle = screen.getByRole("switch", { name: i18n.t("settings:allowRemoteCallers") });
    expect(toggle).not.toBeChecked();
    await user.click(toggle);
    expect(onOrchestratorChange).toHaveBeenCalledWith({
      bindMode: "auto",
      allowMcpYoloProfiles: false,
      followAgentLaunch: false,
      allowRemoteCallers: true,
    });
  });
});
