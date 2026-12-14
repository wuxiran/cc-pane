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
