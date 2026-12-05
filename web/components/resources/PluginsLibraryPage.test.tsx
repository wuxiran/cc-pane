// 插件页：卡片和安装 / 启用确认框用人话列出权限；启用前确认；卸载默认保留数据、可勾选一并删除；随包新版本可更新。
import i18n from "@/i18n";
import { render, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { useActivityBarStore } from "@/stores/useActivityBarStore";
import type { PluginInfo, PluginManifest } from "@/types/plugin";

const svc = vi.hoisted(() => ({
  list: vi.fn(),
  inspect: vi.fn(),
  install: vi.fn(),
  installExample: vi.fn(),
  uninstall: vi.fn(),
  setEnabled: vi.fn(),
}));
vi.mock("@/services/pluginService", () => ({ pluginService: svc, pluginFileUrl: () => "", pluginMediaUrl: () => "" }));
vi.mock("@/services/runtime", async (importOriginal) => ({
  ...(await importOriginal<typeof import("@/services/runtime")>()),
  isTauriRuntime: () => true,
}));

import { usePluginRuntimeStore } from "@/plugins/usePluginRuntimeStore";
import PluginsLibraryPage from "./PluginsLibraryPage";

const manifest = (id: string, permissions: string[], version = "1.0.0"): PluginManifest => ({
  id,
  apiVersion: 2,
  name: id,
  version,
  description: `${id} desc`,
  author: "CC-Panes",
  permissions,
  locales: {},
  entries: { web: "web.js", styles: [] },
});

const plugin = (id: string, permissions: string[], extra: Partial<PluginInfo> = {}): PluginInfo => ({
  id,
  source: "installed",
  manifest: manifest(id, permissions),
  enabled: false,
  error: null,
  dir: `/plugins/${id}`,
  ...extra,
});

describe("PluginsLibraryPage permissions", () => {
  beforeEach(async () => {
    await i18n.changeLanguage("zh-CN");
    Object.values(svc).forEach((fn) => fn.mockReset());
    useActivityBarStore.setState({ appViewMode: "resources" });
    const plugins = [
      plugin("drama", ["ui", "data", "llm"], { bundledVersion: "1.1.0" }),
      plugin("wall", ["ui", "files"], { source: "example" }),
    ];
    svc.list.mockResolvedValue(plugins);
    usePluginRuntimeStore.setState({ plugins, run: {}, views: [], ready: true });
  });

  it("shows permissions in human words on cards", async () => {
    render(<PluginsLibraryPage />);
    const row = await screen.findByTestId("plugin-row-drama");
    expect(within(row).getByText("本地数据")).toBeTruthy();
    expect(within(row).getByText("大模型").getAttribute("title")).toMatch(/API Key/);
    const example = screen.getByTestId("plugin-example-wall");
    expect(within(example).getByText("本地文件")).toBeTruthy();
  });

  it("asks before enabling and lists what the plugin will be able to do", async () => {
    svc.setEnabled.mockResolvedValue(undefined);
    render(<PluginsLibraryPage />);
    const row = await screen.findByTestId("plugin-row-drama");
    await userEvent.click(within(row).getByRole("switch"));
    const dialog = await screen.findByTestId("plugin-install-dialog");
    const list = within(dialog).getByTestId("plugin-permission-list");
    expect(within(list).getByText(/用你在「供应商」里配置的 API Key/)).toBeTruthy();
    expect(svc.setEnabled).not.toHaveBeenCalled();
    await userEvent.click(within(dialog).getByTestId("plugin-install-confirm"));
    await waitFor(() => expect(svc.setEnabled).toHaveBeenCalledWith("drama", true));
  });

  it("offers an update when the bundled copy has a different version", async () => {
    svc.installExample.mockResolvedValue(manifest("drama", [], "1.1.0"));
    render(<PluginsLibraryPage />);
    await userEvent.click(await screen.findByTestId("plugin-update-drama"));
    await waitFor(() => expect(svc.installExample).toHaveBeenCalledWith("drama"));
  });

  it("keeps plugin data on uninstall unless purge is checked", async () => {
    svc.uninstall.mockResolvedValue(undefined);
    render(<PluginsLibraryPage />);
    const row = await screen.findByTestId("plugin-row-drama");
    await userEvent.click(within(row).getByRole("button", { name: "卸载" }));
    let dialog = await screen.findByRole("dialog");
    await userEvent.click(within(dialog).getByRole("button", { name: "卸载" }));
    await waitFor(() => expect(svc.uninstall).toHaveBeenCalledWith("drama", false));

    await userEvent.click(within(await screen.findByTestId("plugin-row-drama")).getByRole("button", { name: "卸载" }));
    dialog = await screen.findByRole("dialog");
    await userEvent.click(within(dialog).getByTestId("plugin-uninstall-purge"));
    await userEvent.click(within(dialog).getByRole("button", { name: "卸载" }));
    await waitFor(() => expect(svc.uninstall).toHaveBeenLastCalledWith("drama", true));
  });
});
