// 启动时的 macOS 权限弹框：缺「完全磁盘访问权限」或「辅助功能」时弹一次，内容与设置 →「隐私与安全」里的面板相同。
// 「稍后」只关本次；「不再提示」写本机偏好，之后只在设置页里看。两项都授权后自动关闭。
import { useEffect, useState } from "react";
import { useTranslation } from "react-i18next";
import { Button } from "@/components/ui/button";
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogFooter,
  DialogHeader,
  DialogTitle,
} from "@/components/ui/dialog";
import MacPermissionsPanel, { missingMacPermissions, useMacPrivacyStatus } from "./MacPermissionsPanel";

const DISMISS_KEY = "cc-panes.macPermissionsDialog.dismissed.v1";

export function isMacPermissionsDialogDismissed(): boolean {
  try {
    return window.localStorage.getItem(DISMISS_KEY) === "1";
  } catch {
    return false;
  }
}

function dismissForever(): void {
  try {
    window.localStorage.setItem(DISMISS_KEY, "1");
  } catch {
    // 存不下就只关本次
  }
}

export default function MacPermissionsDialog() {
  const { t } = useTranslation("settings");
  const { status, loaded, reload } = useMacPrivacyStatus();
  const [open, setOpen] = useState(false);
  const [decided, setDecided] = useState(false);

  // 首次读到状态时决定弹不弹；之后（从系统设置回来）两项都好了就自动关
  useEffect(() => {
    if (!loaded) return;
    if (!decided) {
      setDecided(true);
      if (missingMacPermissions(status) && !isMacPermissionsDialogDismissed()) setOpen(true);
      return;
    }
    if (open && !missingMacPermissions(status)) setOpen(false);
  }, [loaded, status, decided, open]);

  if (!status) return null;

  return (
    <Dialog open={open} onOpenChange={setOpen}>
      <DialogContent data-testid="mac-permissions-dialog" className="sm:max-w-lg">
        <DialogHeader>
          <DialogTitle>{t("macPermissions.dialogTitle")}</DialogTitle>
          <DialogDescription>{t("macPermissions.dialogDesc")}</DialogDescription>
        </DialogHeader>
        <MacPermissionsPanel status={status} onChanged={reload} />
        <DialogFooter>
          <Button
            variant="ghost"
            data-testid="mac-permissions-dismiss"
            onClick={() => {
              dismissForever();
              setOpen(false);
            }}
          >
            {t("macPrivacy.dontShowAgain")}
          </Button>
          <Button variant="outline" data-testid="mac-permissions-later" onClick={() => setOpen(false)}>
            {t("macPermissions.later")}
          </Button>
        </DialogFooter>
      </DialogContent>
    </Dialog>
  );
}
