// 会话实际用的启动程序与配置目录。桌面端专用；web 端没有这条命令，返回 null。
import { invokeIfTauri } from "./runtime";

/** 镜像 cc-panes-core SessionLaunchEnv。 */
export interface SessionLaunchEnv {
  /** 启动程序短名。 */
  launcher: string;
  /** 启动程序的完整路径或命令。 */
  command: string;
  /** 配置目录；缺省 = 不知道（自定义启动程序可能在内部换目录）。 */
  configDir?: string | null;
  /** 配置目录来自 CLI 实际写出的会话记录，而不是按启动参数推算。 */
  configDirObserved?: boolean;
}

export const sessionLaunchEnvService = {
  /** 旧 daemon、普通 shell、远程会话或读取失败时返回 null。 */
  async get(sessionId: string): Promise<SessionLaunchEnv | null> {
    try {
      const result = await invokeIfTauri<SessionLaunchEnv | null>("get_session_launch_env", { sessionId });
      return result && typeof result.launcher === "string" ? result : null;
    } catch {
      return null;
    }
  },
};
