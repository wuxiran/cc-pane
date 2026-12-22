// Tailscale 凭证管理「API 令牌」层级：查看 tailnet 设备、批准等待中的设备、开启 HTTPS。
// 全部由用户点击触发；不提供删除设备。
import { useState } from "react";
import { useTranslation } from "react-i18next";
import { Loader2 } from "lucide-react";
import { toastErr, toastOk } from "@/lib/feedback";
import { Button } from "@/components/ui/button";
import {
  authorizeTailnetDevice,
  enableTailnetHttps,
  getTailnetOverview,
  type TailnetDevice,
  type TailnetOverview,
  type TailscaleOutcome,
} from "@/services/accessService";
import { useCredentialErrorText } from "./TailscaleServeControls";

const LINE_CLASS = "m-0 text-[length:var(--text-small)] leading-5";
const ERROR_TOAST_ID = "tailscale-tailnet-error";

function deviceLabel(device: TailnetDevice): string {
  return device.name || device.hostname || device.id;
}

export default function TailnetOverviewPanel() {
  const { t } = useTranslation("settings");
  const errorText = useCredentialErrorText();
  const [overview, setOverview] = useState<TailnetOverview | null>(null);
  const [busy, setBusy] = useState<string | null>(null);

  async function run(key: string, call: () => Promise<TailscaleOutcome<TailnetOverview>>, doneMessage?: string) {
    setBusy(key);
    try {
      const outcome = await call();
      if (outcome.error) return void toastErr(errorText(outcome.error), { id: ERROR_TOAST_ID });
      setOverview(outcome.value);
      if (doneMessage) toastOk(doneMessage);
    } catch (reason) {
      toastErr(String(reason), { id: ERROR_TOAST_ID });
    } finally {
      setBusy(null);
    }
  }

  const https = overview?.httpsEnabled;
  return (
    <div className="flex flex-col gap-2" data-testid="tailnet-overview">
      <div>
        <Button
          type="button"
          size="sm"
          variant="secondary"
          disabled={busy !== null}
          onClick={() => void run("load", getTailnetOverview)}
          data-testid="tailnet-load"
        >
          {busy === "load" ? <Loader2 className="mr-1 h-3.5 w-3.5 animate-spin" /> : null}
          {t(`webAccessSection.tailscale.credentials.tailnet.${overview ? "refresh" : "load"}`)}
        </Button>
      </div>
      {overview ? (
        <>
          <div className="flex flex-wrap items-center justify-between gap-2">
            <p className={LINE_CLASS} style={{ color: "var(--app-text-secondary)" }} data-testid="tailnet-https">
              {t(`webAccessSection.tailscale.credentials.tailnet.${https === null ? "httpsUnknown" : https ? "httpsOn" : "httpsOff"}`)}
            </p>
            {https === false ? (
              <Button
                type="button"
                size="sm"
                variant="secondary"
                disabled={busy !== null}
                onClick={() => void run("https", enableTailnetHttps, t("webAccessSection.tailscale.credentials.tailnet.httpsEnabled"))}
                data-testid="tailnet-enable-https"
              >
                {t("webAccessSection.tailscale.credentials.tailnet.enableHttps")}
              </Button>
            ) : null}
          </div>
          <p className={LINE_CLASS} style={{ color: "var(--app-text-primary)" }}>
            {t("webAccessSection.tailscale.credentials.tailnet.devices", { count: overview.devices.length })}
          </p>
          {overview.devices.length === 0 ? (
            <p className={LINE_CLASS} style={{ color: "var(--app-text-secondary)" }}>
              {t("webAccessSection.tailscale.credentials.tailnet.noDevices")}
            </p>
          ) : (
            <ul className="m-0 flex list-none flex-col gap-1 p-0">
              {overview.devices.map((device) => (
                <li key={device.id} className="flex flex-wrap items-center justify-between gap-2" data-testid={`tailnet-device-${device.id}`}>
                  <span className={`${LINE_CLASS} min-w-0 break-all`} style={{ color: "var(--app-text-secondary)" }}>
                    <span style={{ color: "var(--app-text-primary)" }}>{deviceLabel(device)}</span>
                    {[device.os, device.addresses[0]].filter(Boolean).map((part) => ` · ${part}`)}
                    {device.authorized ? null : (
                      <span style={{ color: "var(--app-status-warning)" }}>
                        {` · ${t("webAccessSection.tailscale.credentials.tailnet.pending")}`}
                      </span>
                    )}
                  </span>
                  {device.authorized ? null : (
                    <Button
                      type="button"
                      size="sm"
                      variant="secondary"
                      disabled={busy !== null}
                      onClick={() =>
                        void run(
                          device.id,
                          () => authorizeTailnetDevice(device.id),
                          t("webAccessSection.tailscale.credentials.tailnet.authorized", { name: deviceLabel(device) }),
                        )
                      }
                    >
                      {t("webAccessSection.tailscale.credentials.tailnet.authorize")}
                    </Button>
                  )}
                </li>
              ))}
            </ul>
          )}
        </>
      ) : null}
    </div>
  );
}
