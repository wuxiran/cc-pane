import "@/i18n";
import { act, render, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { beforeEach, describe, expect, it, vi } from "vitest";
import i18n from "@/i18n";

vi.mock("@/services/nativeDialog", () => ({ nativeConfirm: vi.fn(async () => true) }));
vi.mock("@/components/ui/toast", () => ({ toast: { success: vi.fn(), error: vi.fn(), warning: vi.fn() } }));
vi.mock("@/components/settings/settingsNavigation", () => ({ navigateToSettings: vi.fn() }));
vi.mock("@/services/deviceService", () => ({
  listDeviceAccess: vi.fn(async () => []),
  revokeDeviceAccess: vi.fn(async () => undefined),
}));

import * as deviceService from "@/services/deviceService";
import { navigateToSettings } from "@/components/settings/settingsNavigation";
import { useSettingsStore } from "@/stores";
import ConnectedClientsSection from "./ConnectedClientsSection";
import { DEVICE_ACCESS_CHANGED_EVENT } from "./useDeviceAccessList";

const tr = (key: string, options?: Record<string, unknown>) => String(i18n.t(key as never, options as never));
const minutesAgo = (minutes: number) => new Date(Date.now() - minutes * 60_000).toISOString();

const ipad = {
  id: "ipad", name: "iPad Pro", hint: "ccp_dev_aaaaaa", createdAt: minutesAgo(600),
  expiresAt: null, expired: false, lastSeenAt: minutesAgo(1), lastIp: "192.168.1.5",
};
const phone = {
  id: "phone", name: "iPhone", hint: "ccp_dev_bbbbbb", createdAt: minutesAgo(600),
  expiresAt: null, expired: false, lastSeenAt: minutesAgo(30), lastIp: null,
};

function setWebAccess(webAccess: { enabled: boolean; allowDevices: boolean }) {
  useSettingsStore.setState({ settings: { webAccess } } as never);
}

beforeEach(() => {
  vi.clearAllMocks();
  setWebAccess({ enabled: true, allowDevices: true });
  vi.mocked(deviceService.listDeviceAccess).mockResolvedValue([ipad, phone]);
});

describe("ConnectedClientsSection", () => {
  it("列出令牌客户端：在线 / 最近活跃 / hint / 有效期", async () => {
    render(<ConnectedClientsSection />);
    const online = await screen.findByTestId("connected-client-ipad");
    expect(within(online).getByTestId("connected-client-activity")).toHaveTextContent(tr("settings:deviceAccess.activity.online"));
    expect(online).toHaveTextContent("ccp_dev_aaaaaa");
    expect(online).toHaveTextContent(tr("settings:deviceAccess.expiry.neverShort"));
    const idle = screen.getByTestId("connected-client-phone");
    expect(idle).toHaveTextContent(tr("settings:deviceAccess.activity.minutes", { count: 30 }));
  });

  it("吊销：确认后调用现有命令并重读列表", async () => {
    const user = userEvent.setup();
    render(<ConnectedClientsSection />);
    const row = await screen.findByTestId("connected-client-phone");
    await user.click(within(row).getByRole("button", { name: tr("sidebar:devices.clients.actions", { name: "iPhone" }) }));
    vi.mocked(deviceService.listDeviceAccess).mockResolvedValue([ipad]);
    await user.click(await screen.findByRole("menuitem", { name: tr("sidebar:devices.access.revoke") }));
    expect(deviceService.revokeDeviceAccess).toHaveBeenCalledWith("phone");
    await waitFor(() => expect(screen.queryByTestId("connected-client-phone")).not.toBeInTheDocument());
  });

  it("空态给去配对入口，指向设置里的配对码", async () => {
    const user = userEvent.setup();
    vi.mocked(deviceService.listDeviceAccess).mockResolvedValue([]);
    render(<ConnectedClientsSection />);
    await user.click(await screen.findByTestId("connected-clients-pair"));
    expect(navigateToSettings).toHaveBeenCalledWith({ paneId: "web-access", targetSectionId: "web-access-clients" });
  });

  it("Web 访问未开启时显示提示与跳转设置", async () => {
    const user = userEvent.setup();
    setWebAccess({ enabled: false, allowDevices: true });
    render(<ConnectedClientsSection />);
    const gate = screen.getByTestId("connected-clients-gate");
    expect(gate).toHaveTextContent(tr("sidebar:devices.clients.webDisabled"));
    await user.click(within(gate).getByRole("button", { name: tr("sidebar:devices.clients.openSettings") }));
    expect(navigateToSettings).toHaveBeenCalledWith({ paneId: "web-access", targetSectionId: "web-access-root" });
    await screen.findByTestId("connected-client-ipad");
  });

  it("未允许其他设备时提示，且空列表不再重复给配对引导", async () => {
    setWebAccess({ enabled: true, allowDevices: false });
    vi.mocked(deviceService.listDeviceAccess).mockResolvedValue([]);
    render(<ConnectedClientsSection />);
    expect(screen.getByTestId("connected-clients-gate")).toHaveTextContent(tr("sidebar:devices.clients.devicesNotAllowed"));
    await waitFor(() => expect(deviceService.listDeviceAccess).toHaveBeenCalled());
    expect(screen.queryByTestId("connected-clients-empty")).not.toBeInTheDocument();
  });

  it("令牌变化广播（如设置里配对成功）后立即重读", async () => {
    vi.mocked(deviceService.listDeviceAccess).mockResolvedValue([]);
    render(<ConnectedClientsSection />);
    await screen.findByTestId("connected-clients-empty");
    vi.mocked(deviceService.listDeviceAccess).mockResolvedValue([ipad]);
    act(() => {
      window.dispatchEvent(new Event(DEVICE_ACCESS_CHANGED_EVENT));
    });
    await screen.findByTestId("connected-client-ipad");
  });
});
