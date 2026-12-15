import { useState } from "react";
import { useTranslation } from "react-i18next";
import { getErrorMessage } from "@/utils";
import { getErrorCode } from "@/utils/errorTranslation";
import { reconnectSavedDeviceSession } from "./openRemoteSession";

interface Props {
  deviceId: string;
  sessionId: string;
  tabId: string;
  leafId: string;
  title: string;
}

// A saved device tab has no proof of a live Web lease. Only reconnect on
// explicit request, before mounting TerminalView or accepting any input.
export default function DeviceSessionReconnect({ deviceId, sessionId, tabId, leafId, title }: Props) {
  const { t } = useTranslation("sidebar");
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");
  const reconnect = async () => {
    setBusy(true);
    setError("");
    try {
      await reconnectSavedDeviceSession(deviceId, sessionId, tabId, leafId);
    } catch (reason) {
      setError(getErrorCode(reason) === "SESSION_CLAIMED"
        ? t("devices.sessionClaimed")
        : t("devices.openFailed", { error: getErrorMessage(reason) }));
    } finally {
      setBusy(false);
    }
  };
  return (
    <div className="flex h-full min-h-0 flex-col items-center justify-center gap-3 p-4 text-center text-sm">
      <span className="max-w-full truncate">{title}</span>
      {error && <p role="alert" className="max-w-md text-[var(--status-warning)]">{error}</p>}
      <button type="button" disabled={busy} onClick={() => void reconnect()}
        className="rounded bg-[var(--app-active)] px-3 py-1.5 hover:bg-[var(--app-hover)] disabled:opacity-50">
        {busy ? t("devices.deployStep.connect") : t("devices.open")}
      </button>
    </div>
  );
}
