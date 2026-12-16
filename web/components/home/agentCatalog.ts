// 首页「安装其他 Agent」的推荐清单：列哪些、什么顺序由这里定；
// 名字、主页与安装命令来自适配器的 descriptor（docs/124），改命令去 cc-cli-adapters。
import {
  CLI_DESCRIPTORS,
  type InstallMethod,
  type InstallPlatform,
  type LaunchableCliTool,
} from "@/lib/cliDescriptors";
import type { PackageManagerId } from "@/types";

export type { InstallMethod, InstallPlatform };

export interface AgentCatalogEntry {
  id: string;
  name: string;
  homepage: string;
  methods: readonly InstallMethod[];
}

/** label 取这个值时，UI 显示 i18n 的「官方脚本」。 */
export const OFFICIAL_SCRIPT_LABEL = "script";

/** 没有核实过主页的 CLI（Kiro / fx / Muse）不进推荐清单。 */
const CATALOG_ORDER: readonly LaunchableCliTool[] = [
  "claude",
  "codex",
  "gemini",
  "opencode",
  "antigravity",
  "cursor",
  "kimi",
  "grok",
  "pi",
  "omp",
  "jcode",
  "freehand",
];

export const AGENT_CATALOG: readonly AgentCatalogEntry[] = CATALOG_ORDER.flatMap((id) => {
  const { productName, install } = CLI_DESCRIPTORS[id];
  if (!install.homepage) return [];
  return [{ id, name: productName, homepage: install.homepage, methods: install.methods }];
});

export function currentInstallPlatform(): InstallPlatform {
  if (typeof navigator === "undefined") return "mac";
  const probe = `${navigator.platform ?? ""} ${navigator.userAgent ?? ""}`.toLowerCase();
  if (probe.includes("win")) return "windows";
  if (probe.includes("mac")) return "mac";
  return "linux";
}

/** 本机包管理器探测结果；undefined = 旧后端未上报，一律当作可用。 */
export type PackageManagerAvailability = Partial<Record<PackageManagerId, boolean>> | undefined;

export function isMethodAvailable(method: InstallMethod, available: PackageManagerAvailability): boolean {
  if (!method.requires || !available) return true;
  return available[method.requires] !== false;
}

/** 当前平台可用的安装方式；给了探测结果时，本机能直接跑的排前面（同组内保持官方推荐顺序）。 */
export function installMethodsFor(
  entry: AgentCatalogEntry,
  platform: InstallPlatform,
  available?: PackageManagerAvailability,
): InstallMethod[] {
  const methods = entry.methods.filter((method) => method.platforms.includes(platform));
  return [
    ...methods.filter((method) => isMethodAvailable(method, available)),
    ...methods.filter((method) => !isMethodAvailable(method, available)),
  ];
}

/**
 * 在应用内终端里实际执行的命令。Windows 的 `irm … | iex` 只能在 PowerShell 里跑，
 * 而内置终端可能是 cmd / Git Bash，所以统一包一层 powershell；其余原样。
 */
export function terminalRunCommand(command: string, platform: InstallPlatform): string {
  if (platform !== "windows" || !command.startsWith("irm ")) return command;
  return `powershell -NoProfile -ExecutionPolicy Bypass -Command "${command.replace(/"/g, '\\"')}"`;
}

/** 给其他入口（环境预检卡等）取一条首选安装命令。 */
export function primaryInstallCommand(id: string, platform: InstallPlatform = currentInstallPlatform()): string | undefined {
  const entry = AGENT_CATALOG.find((candidate) => candidate.id === id);
  return entry ? installMethodsFor(entry, platform)[0]?.command : undefined;
}

/** 推荐清单里、本机尚未安装的条目；已安装集合按 CLI id 判定。 */
export function pendingCatalogEntries(installedIds: ReadonlySet<string>, platform: InstallPlatform): AgentCatalogEntry[] {
  return AGENT_CATALOG.filter(
    (entry) => !installedIds.has(entry.id) && installMethodsFor(entry, platform).length > 0,
  );
}
