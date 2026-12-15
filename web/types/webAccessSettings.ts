export interface WebAccessSettings {
  enabled: boolean;
  autoOpen: boolean;
  port: number;
  allowLan: boolean;
  ipWhitelist: string[];
  authEnabled: boolean;
  username: string;
  passwordSalt: string | null;
  passwordHash: string | null;
  lockOnIdleMinutes: number;
  /** 远程只读模式：非回环来源（含 Tailscale Serve 转发）仅允许只读操作 */
  remoteReadOnly: boolean;
  /** 远程只读的例外：已通过密码登录的远程会话允许写入；未配置密码时不生效 */
  remoteAuthenticatedWrite: boolean;
  /** 允许远程来源强制抢占终端写权限（默认关，与 Rust `allow_remote_force_adopt` 同口径） */
  allowRemoteForceAdopt?: boolean;
  allowDevices?: boolean; // 允许其他 CC-Panes 设备凭令牌连接本机（docs/111）
  /** CC-Panes 替用户管 Tailscale 到哪一层（默认 none；密钥只存系统钥匙串，不在设置里） */
  tailscaleCredentialMode?: TailscaleCredentialMode;
}

/** Tailscale 凭证管理层级（与 Rust `TailscaleCredentialMode` 同口径） */
export type TailscaleCredentialMode = "none" | "guided" | "authKey" | "api";

/** Tailscale 探测结果（detect_tailscale_status，只读探测） */
export interface TailscaleStatus {
  installed: boolean;
  backendState: string | null;
  dnsName: string | null;
  tailscaleIps: string[];
}

export interface WebAccessStatus {
  enabled: boolean;
  running: boolean;
  pid: number | null;
  url: string;
  bindHost: string;
  port: number;
  lanRequested: boolean;
  lanActive: boolean;
  authRequired: boolean;
  passwordConfigured: boolean;
}
