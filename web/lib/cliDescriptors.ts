// 各 CLI 静态知识的前端入口（docs/124 descriptor 组）。
//
// 数据由 Rust 适配器的 descriptor 生成，测试 `web_json_matches_descriptors` 保证一致；
// 改值去 cc-cli-adapters，再用 `UPDATE_CLI_DESCRIPTORS=1` 重新生成，不要手改 JSON。
// 图标、文案翻译、展示顺序是纯界面内容，留在各组件。
import raw from "@/lib/cliDescriptors.json";
import type { ProviderType } from "@/types/provider";
import type { PackageManagerId } from "@/types/settings";
import type { KnownCliTool } from "@/types/terminal";

export type LaunchableCliTool = Exclude<KnownCliTool, "none">;

export type InstallPlatform = "mac" | "linux" | "windows";

export interface InstallMethod {
  /** 方式名（Homebrew / npm…），专有名词不走 i18n；`script` = 官方脚本，界面换成对应文案。 */
  label: string;
  command: string;
  platforms: readonly InstallPlatform[];
  /** 依赖的包管理器/工具；本机没有时这条排到后面并标「未检测到」。 */
  requires?: PackageManagerId;
}

export interface CliDescriptor {
  productName: string;
  shortName: string;
  executable: string;
  /** CLI 本身没有权限确认、始终全自动，没有 YOLO 参数可传。 */
  alwaysAutoApproves: boolean;
  compatibleProviderTypes: readonly ProviderType[];
  /** 登录账号用哪个环境变量指目录；null = 不支持登录账号。 */
  loginDirEnvVar: string | null;
  install: {
    homepage: string | null;
    methods: readonly InstallMethod[];
    /** 启动报「未安装」时附在错误后面的整句提示。 */
    missingHint: string | null;
  };
}

type Raw = typeof raw;

// 编译期穷举：JSON 少一个 CLI，下面的赋值报错；多一个 KNOWN_CLI_TOOLS 不认识的，AssertNever 报错。
type AssertNever<T extends never> = T;
export type UnknownDescriptorIds = AssertNever<Exclude<keyof Raw, LaunchableCliTool>>;

export const CLI_DESCRIPTORS: Readonly<Record<LaunchableCliTool, CliDescriptor>> =
  raw satisfies Record<LaunchableCliTool, object> as Record<LaunchableCliTool, CliDescriptor>;

/** 支持登录账号的 CLI。 */
export type LoginAccountCliTool = {
  [Id in keyof Raw]: Raw[Id]["loginDirEnvVar"] extends string ? Id : never;
}[keyof Raw];

/** 未知 CLI（含 `none`）返回 undefined。 */
export function cliDescriptorFor(cliTool: string): CliDescriptor | undefined {
  return Object.prototype.hasOwnProperty.call(CLI_DESCRIPTORS, cliTool)
    ? CLI_DESCRIPTORS[cliTool as LaunchableCliTool]
    : undefined;
}

/** 按 descriptor 推导一张「每个 CLI 一项」的表。 */
export function mapCliDescriptors<T>(
  project: (descriptor: CliDescriptor, id: LaunchableCliTool) => T,
): Record<LaunchableCliTool, T> {
  return Object.fromEntries(
    Object.entries(CLI_DESCRIPTORS).map(([id, descriptor]) => [
      id,
      project(descriptor, id as LaunchableCliTool),
    ]),
  ) as Record<LaunchableCliTool, T>;
}
