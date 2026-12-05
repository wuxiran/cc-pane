// 界面插件的后端命令（仅桌面版；网页版没有插件）。
import { convertFileSrc, invoke } from "@tauri-apps/api/core";
import type { PluginInfo, PluginManifest } from "@/types/plugin";

export interface PluginMediaFile {
  name: string;
  path: string;
}

export const pluginService = {
  list: () => invoke<PluginInfo[]>("plugin_list"),
  inspect: (path: string) => invoke<PluginManifest>("plugin_inspect", { path }),
  install: (path: string) => invoke<PluginManifest>("plugin_install", { path }),
  installExample: (id: string) => invoke<PluginManifest>("plugin_install_example", { id }),
  /** 默认保留 `plugin-data/<id>`；`purgeData` 为 true 时一起删。 */
  uninstall: (id: string, purgeData = false) => invoke<void>("plugin_uninstall", { id, purgeData }),
  setEnabled: (id: string, enabled: boolean) => invoke<void>("plugin_set_enabled", { id, enabled }),

  // apiVersion 2：后端按已装清单再核一遍权限
  dataGet: (pluginId: string, key: string) => invoke<unknown>("plugin_data_get", { pluginId, key }),
  dataSet: (pluginId: string, key: string, value: unknown) => invoke<void>("plugin_data_set", { pluginId, key, value }),
  dataDelete: (pluginId: string, key: string) => invoke<boolean>("plugin_data_delete", { pluginId, key }),
  dataList: (pluginId: string, prefix?: string) => invoke<string[]>("plugin_data_list", { pluginId, prefix: prefix ?? null }),
  mediaDir: (pluginId: string) => invoke<string>("plugin_media_dir", { pluginId }),
  mediaImport: (pluginId: string, path: string) => invoke<PluginMediaFile>("plugin_media_import", { pluginId, path }),
  mediaRemove: (pluginId: string, name: string) => invoke<boolean>("plugin_media_remove", { pluginId, name }),
  mediaList: (pluginId: string) => invoke<string[]>("plugin_media_list", { pluginId }),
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

/**
 * 插件媒体文件（`plugin-data/<id>/media/<name>`）的地址：走 Tauri asset 协议，
 * 和壁纸视频同一条路，支持 Range 请求，<video> 可以拖进度。
 */
export function pluginMediaUrl(mediaDir: string, name: string): string {
  const sep = mediaDir.includes("\\") && !mediaDir.includes("/") ? "\\" : "/";
  return convertFileSrc(`${mediaDir.replace(/[\\/]+$/, "")}${sep}${name}`);
}
