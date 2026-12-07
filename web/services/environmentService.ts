// 开发环境探测：Node.js / Git / WSL / CLI 工具安装状态（首启预检与设置页共用）。
// 从 terminalService 拆出（行数棘轮约束），语义不变。
import { apiGet, invokeOrApi } from "./apiClient";
import type { EnvironmentInfo } from "@/types";
import type { EgoBrowserStatus, EnvironmentInfoRaw } from "@/types/settings";

/** 将 Rust 返回的 cliTools 数组规范化为含向后兼容字段的 EnvironmentInfo */
export function normalizeEnvironmentInfo(raw: EnvironmentInfoRaw): EnvironmentInfo {
  const findTool = (id: string) => {
    const tool = raw.cliTools?.find((t) => t.id === id);
    return {
      installed: tool?.installed ?? false,
      version: tool?.version ?? null,
    };
  };
  return {
    ...raw,
    git: raw.git ?? { installed: false, version: null },
    wsl: raw.wsl ?? { installed: false, version: null, applicable: false },
    cliTools: raw.cliTools ?? [],
    claude: findTool("claude"),
    codex: findTool("codex"),
  };
}

/** 检测开发环境（Node.js + Git + WSL + CLI 工具） */
export async function checkEnvironment(): Promise<EnvironmentInfo> {
  const raw = await invokeOrApi<EnvironmentInfoRaw>("check_environment", undefined, () =>
    apiGet<EnvironmentInfoRaw>("/api/environment"),
  );
  return normalizeEnvironmentInfo(raw);
}

/** 只探 ego lite 的 `ego-browser` 命令（设置页「Agent 默认浏览器」）。Web 端退回整份环境检测里取。 */
export async function egoBrowserStatus(): Promise<EgoBrowserStatus> {
  return invokeOrApi<EgoBrowserStatus>("ego_browser_status", undefined, async () => {
    const raw = await apiGet<EnvironmentInfoRaw>("/api/environment");
    return raw.egoBrowser ?? { installed: false, version: null };
  });
}
