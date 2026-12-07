// 文件树右键「发到手机」（docs/119）：只有一台已配对设备（或没有）时直接发 / 提示；
// 多台时弹框选「全部设备」或某一台。手机由 cc-panes-web 推送后自动下载。
import { useCallback, useState } from "react";
import { useTranslation } from "react-i18next";
import { Smartphone } from "lucide-react";
import {
  Dialog, DialogContent, DialogDescription, DialogFooter, DialogHeader, DialogTitle,
} from "@/components/ui/dialog";
import { Button } from "@/components/ui/button";
import { toast } from "@/components/ui/toast";
import { listDeviceAccess, type DeviceAccessRecord } from "@/services/deviceService";
import { sendToPhone } from "@/services/transferService";
import { getErrorMessage } from "@/utils";

interface Pending {
  path: string;
  name: string;
  devices: DeviceAccessRecord[];
}

export function useSendToPhone() {
  const { t } = useTranslation(["sidebar", "common"]);
  const [pending, setPending] = useState<Pending | null>(null);
  const [sending, setSending] = useState(false);

  const send = useCallback(
    async (path: string, name: string, deviceId: string | null, targetName: string) => {
      setSending(true);
      try {
        await sendToPhone(path, { deviceId });
        toast.success(t("filetree.sendToPhoneSent", { name, target: targetName }));
        setPending(null);
      } catch (reason) {
        toast.error(t("filetree.sendToPhoneFailed", { error: getErrorMessage(reason) }));
      } finally {
        setSending(false);
      }
    },
    [t],
  );

  const start = useCallback(
    async (path: string, name: string) => {
      let devices: DeviceAccessRecord[];
      try {
        devices = ((await listDeviceAccess()) ?? []).filter((device) => !device.expired);
      } catch (reason) {
        toast.error(t("filetree.sendToPhoneFailed", { error: getErrorMessage(reason) }));
        return;
      }
      if (devices.length === 0) {
        toast.info(t("filetree.sendToPhoneNoDevices"));
        return;
      }
      if (devices.length === 1) {
        await send(path, name, null, devices[0].name);
        return;
      }
      setPending({ path, name, devices });
    },
    [send, t],
  );

  const dialog = (
    <Dialog open={pending !== null} onOpenChange={(open) => !open && !sending && setPending(null)}>
      <DialogContent className="sm:max-w-sm" data-testid="send-to-phone-dialog">
        <DialogHeader>
          <DialogTitle>{t("filetree.sendToPhoneTitle")}</DialogTitle>
          <DialogDescription className="break-all">{pending?.name}</DialogDescription>
        </DialogHeader>
        <div className="flex flex-col gap-1.5">
          <Button
            type="button"
            variant="outline"
            className="justify-start"
            disabled={sending}
            onClick={() => pending && void send(pending.path, pending.name, null, t("filetree.sendToPhoneAll"))}
          >
            <Smartphone className="mr-2 h-4 w-4" />
            {t("filetree.sendToPhoneAll")}
          </Button>
          {pending?.devices.map((device) => (
            <Button
              key={device.id}
              type="button"
              variant="ghost"
              className="justify-start"
              disabled={sending}
              onClick={() => void send(pending.path, pending.name, device.id, device.name)}
            >
              <Smartphone className="mr-2 h-4 w-4 opacity-60" />
              {device.name}
            </Button>
          ))}
        </div>
        <DialogFooter>
          <Button type="button" variant="outline" disabled={sending} onClick={() => setPending(null)}>
            {t("common:cancel")}
          </Button>
        </DialogFooter>
      </DialogContent>
    </Dialog>
  );

  return { start, dialog };
}
