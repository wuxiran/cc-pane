// 界面插件的后端命令（仅桌面版；网页版没有插件）。
import { convertFileSrc, invoke } from "@tauri-apps/api/core";
import type { Workspace, WorkspaceProject } from "@/types";
import type { PluginInfo, PluginManifest } from "@/types/plugin";

export interface PluginMediaFile {
  name: string;
  path: string;
}

export interface PluginTreeFile {
  /** 相对目标目录，只允许普通路径段。 */
  path: string;
  content: string;
  /** Unix 上设成可执行（脚本）。 */
  executable?: boolean;
}

export interface PluginTreeReport {
  root: string;
  written: string[];
  kept: string[];
}

export interface PluginPickOptions {
  title?: string;
  filters?: Array<{ name: string; extensions: string[] }>;
  multiple?: boolean;
  directory?: boolean;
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
  /** 原生选择框；选文件夹时后端把它记为该插件的 fs 授权目录。 */
  filesPick: (pluginId: string, options: PluginPickOptions) => invoke<string[]>("plugin_files_pick", { pluginId, options }),
  fsWriteTree: (pluginId: string, targetDir: string, files: PluginTreeFile[], dirs: string[]) =>
    invoke<PluginTreeReport>("plugin_fs_write_tree", { pluginId, targetDir, files, dirs }),
  workspaceCreate: (pluginId: string, request: { name: string; path?: string; files?: PluginTreeFile[]; dirs?: string[] }) =>
    invoke<{ workspace: Workspace; scaffold: PluginTreeReport | null }>("plugin_workspace_create", {
      pluginId,
      name: request.name,
      path: request.path ?? null,
      files: request.files ?? null,
      dirs: request.dirs ?? null,
    }),
  workspaceAddProject: (pluginId: string, workspaceName: string, path: string) =>
    invoke<WorkspaceProject>("plugin_workspace_add_project", { pluginId, workspaceName, path }),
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
