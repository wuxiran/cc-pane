// 界面插件的后端命令（仅桌面版；网页版没有插件）。
import { convertFileSrc, invoke } from "@tauri-apps/api/core";
import type { PluginInfo, PluginManifest } from "@/types/plugin";

export const pluginService = {
  list: () => invoke<PluginInfo[]>("plugin_list"),
  inspect: (path: string) => invoke<PluginManifest>("plugin_inspect", { path }),
  install: (path: string) => invoke<PluginManifest>("plugin_install", { path }),
  installExample: (id: string) => invoke<PluginManifest>("plugin_install_example", { id }),
  uninstall: (id: string) => invoke<void>("plugin_uninstall", { id }),
  setEnabled: (id: string, enabled: boolean) => invoke<void>("plugin_set_enabled", { id, enabled }),
};

/**
 * 插件文件的地址：`ccplugin://localhost/<id>/<path>`（Windows 是 `http://ccplugin.localhost/...`）。
 * 按段编码、保留 `/`，插件模块里的相对 import 才能解析。
 */
export function pluginFileUrl(id: string, path: string): string {
  const base = convertFileSrc("", "ccplugin");
  const segments = [id, ...path.split("/").filter((part) => part && part !== ".")];
  return base.replace(/\/?$/, "/") + segments.map(encodeURIComponent).join("/");
}
