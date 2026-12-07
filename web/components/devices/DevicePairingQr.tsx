// 配对二维码（本地生成 SVG，不请求任何远程服务）。内容是局域网 Web 地址 + `?pair=<配对码>`：
// - 系统相机扫码打开本机 Web 客户端（Web 端忽略 pair 参数）；
// - iOS App 配对页「扫描电脑上的二维码」读出地址和配对码直接配对（cc-panes-ios PairingQRPayload）。
// 配对码本来就显示在二维码旁边、5 分钟过期且一次性；Web 密码绝不进码。
import { QRCodeSVG } from "qrcode.react";
import { useTranslation } from "react-i18next";
import { SettingsHint } from "@/components/settings/layout";

const LOOPBACK_HOSTS = new Set(["localhost", "127.0.0.1", "::1", "[::1]", "0.0.0.0"]);

function isLoopbackAddress(address: string): boolean {
  try {
    const host = new URL(address).hostname.toLowerCase();
    return LOOPBACK_HOSTS.has(host) || host.startsWith("127.");
  } catch {
    return true;
  }
}

/** 取地址列表里第一个非回环地址作为二维码内容（带上配对码）；没有则返回 null。 */
export function pairingQrPayload(addresses: readonly string[], code?: string | null): string | null {
  const address = addresses.find((item) => !isLoopbackAddress(item));
  if (!address) return null;
  if (!code) return address;
  const url = new URL(address);
  url.searchParams.set("pair", code);
  return url.toString();
}

export default function DevicePairingQr({ addresses, code }: { addresses: readonly string[]; code?: string | null }) {
  const { t } = useTranslation("sidebar");
  const payload = pairingQrPayload(addresses, code);
  if (!payload) {
    return (
      <div data-testid="device-pairing-qr-hint">
        <SettingsHint>{t("devices.access.qrNeedsNetwork")}</SettingsHint>
      </div>
    );
  }
  return (
    <figure className="flex shrink-0 flex-col items-center gap-1" data-testid="device-pairing-qr" data-payload={payload}>
      {/* 深色模块 + 浅色静区：暗色主题下也保持可扫 */}
      <div className="rounded-md bg-white p-2">
        <QRCodeSVG value={payload} size={120} level="M" bgColor="#ffffff" fgColor="#000000" />
      </div>
      <figcaption className="text-[length:var(--text-small)] text-[var(--app-text-tertiary)]">
        {t("devices.access.qrCaption")}
      </figcaption>
    </figure>
  );
}
