/** 隐私与安全开关（镜像 cc-panes-core PrivacySettings）。全部默认关闭：关着时界面上不出现任何入口。 */
export interface PrivacySettings {
  /** 中转纯度检测：供应商卡片 / 首页的标记、标签页右键入口。只测 API key 账号。 */
  channelPurity: boolean;
  /** 统一关闭 Agent 遥测：只在用 API key 账号启动时注入各 CLI 官方的关遥测变量；登录账号不碰。 */
  disableTelemetry: boolean;
  hideAccounts: boolean; // 截图隐藏账号：账号名、邮箱、中转域名等打码，只影响本机显示
  /** 密钥脱敏网关（docs/117）：本机 Claude/Codex 的 API key 会话经本机网关脱敏后转发；订阅登录不走。 */
  redactGateway: boolean;
}

/** 隐私开关全部默认关闭——不跟实验功能走 Dev 默认全开。 */
export const DEFAULT_PRIVACY_SETTINGS: PrivacySettings = { channelPurity: false, disableTelemetry: false, hideAccounts: false, redactGateway: false };
