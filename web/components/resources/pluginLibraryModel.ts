// 资源库 · 插件页的纯逻辑：按界面语言取名字 / 描述、分区、每行的状态。
import type { PluginRunState } from "@/plugins/usePluginRuntimeStore";
import type { PluginInfo, PluginManifest } from "@/types/plugin";

export type PluginLangKey = "zh" | "en";

export function localized(manifest: PluginManifest | null, fallbackId: string, lang: PluginLangKey) {
  if (!manifest) return { name: fallbackId, description: "" };
  const locale = manifest.locales?.[lang];
  return {
    name: locale?.name?.trim() || manifest.name,
    description: locale?.description?.trim() || manifest.description,
  };
}

export function splitPlugins(plugins: readonly PluginInfo[]) {
  return {
    installed: plugins.filter((p) => p.source === "installed"),
    examples: plugins.filter((p) => p.source === "example" && p.manifest && !p.error),
  };
}

export type PluginRowStatus =
  | { kind: "off" }
  | { kind: "loading" }
  | { kind: "active" }
  | { kind: "invalid"; message: string }
  | { kind: "crashed"; message: string };

/** 一行插件现在的状态：清单错误优先，其次看运行时。 */
export function rowStatus(plugin: PluginInfo, run: PluginRunState | undefined): PluginRowStatus {
  if (plugin.error) return { kind: "invalid", message: plugin.error };
  if (!plugin.enabled) return { kind: "off" };
  if (run?.status === "error") return { kind: "crashed", message: run.error };
  if (run?.status === "active") return { kind: "active" };
  return { kind: "loading" };
}

export function matchesQuery(plugin: PluginInfo, query: string, lang: PluginLangKey): boolean {
  const q = query.trim().toLowerCase();
  if (!q) return true;
  const { name, description } = localized(plugin.manifest, plugin.id, lang);
  return [plugin.id, name, description, plugin.manifest?.author ?? ""].some((text) => text.toLowerCase().includes(q));
}
