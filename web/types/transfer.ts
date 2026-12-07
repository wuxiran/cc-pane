// 手机 ⇄ 电脑文件传输记录（docs/119）。与 cc-panes-core `TransferView` 一致（camelCase）。

export type TransferDirection = "toPhone" | "toComputer";
export type TransferSender = "desktop" | "agent" | "cli" | "device";

export interface Transfer {
  id: string;
  direction: TransferDirection;
  fileName: string;
  size: number;
  mimeType: string;
  /** toPhone = 源文件；toComputer = 保存位置 */
  path: string;
  note?: string | null;
  sender: TransferSender;
  senderLabel?: string | null;
  /** toPhone：null = 所有已配对设备 */
  targetDeviceId?: string | null;
  /** toComputer：上传的设备 */
  sourceDeviceId?: string | null;
  sessionId?: string | null;
  createdAt: number;
  expiresAt: number;
  /** 已确认收到的设备 id */
  deliveredTo?: string[];
  /** 桌面端：至少一台设备收到；设备端：本设备是否收到 */
  delivered: boolean;
}
