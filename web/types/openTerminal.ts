import type { LaunchProviderSelection } from "./launch-profile";
import type { CliTool, LaunchAdapterOptions, WslLaunchInfo } from "./terminal";

/** 打开终端的选项 */
export interface OpenTerminalOptions {
  path: string;
  launchCwd?: string;
  workspaceName?: string;
  providerId?: string;
  /** 供应商下的账号；不指定时用供应商的默认账号。 */
  providerAccountId?: string;
  modelId?: string;
  providerSelection?: LaunchProviderSelection;
  launchProfileId?: string;
  workspacePath?: string;
  workspaceSnapshotId?: string;
  cliTool?: CliTool;
  resumeId?: string;
  ssh?: import("./workspace").SshConnectionInfo;
  wsl?: WslLaunchInfo;
  machineName?: string;
  /** 显式指定落位布局；缺省时由 workspaceName 经 findLayoutForWorkspace 推导 */
  targetLayoutId?: string;
  /**
   * 落位策略（未给 targetLayoutId 时生效）：
   * - 缺省 `"current"`：当前布局未绑定或已匹配就用当前布局（用户正看着它），否则找绑定该工作空间的布局，再不行留在当前布局。
   * - `"workspace"`：只认绑定该工作空间的布局，没有就新建一个以工作空间命名并绑定。工作台这类看不到布局的入口用它。
   */
  layoutPlacement?: "current" | "workspace";
  skipMcp?: boolean;
  appendSystemPrompt?: string;
  initialPrompt?: string;
  /** per-launch YOLO 覆盖：undefined = 跟随 launch profile */
  yolo?: boolean;
  adapterOptions?: LaunchAdapterOptions;
  /** 续接时即使这个对话已有 PTY 在跑也新开一份（默认会改为打开在跑的那个）。 */
  forceNewResume?: boolean;
  /**
   * 真的开了新终端时回调这次启动的 launch id（续接到已在跑的 PTY 时不回调）。
   * 工作台用它把从卡上开的会话精确挂到那张卡上。
   */
  onLaunchId?: (launchId: string) => void;
}
