// 启动时的一次性询问：探测到用户自己的 DeepSeek Harness 环境（`$DSH_HOME` 或 `~/.dsh`）
// 且还没决定过时弹出。「复制」= 关联并立即同步，之后两边双向同步；「不用」记下来不再问，
// 设置 → CLI 启动命令 里仍可随时关联。右上角关闭只关本次。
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
import { toastErr, toastOk } from "@/lib/feedback";
import { useDshEnvironment } from "@/hooks/useDshEnvironment";
import { dshService } from "@/services/dshService";

export default function DshLinkDialog() {
  const { t } = useTranslation("settings");
  const { info, refresh } = useDshEnvironment();
  const [open, setOpen] = useState(false);
  const [decided, setDecided] = useState(false);
  const [busy, setBusy] = useState(false);

  useEffect(() => {
    if (!info || decided) return;
    setDecided(true);
    if (info.userHome && info.link === "none") setOpen(true);
  }, [info, decided]);

  if (!info?.userHome) return null;

  const link = async () => {
    setBusy(true);
    try {
      const summary = await dshService.link();
      toastOk(t("dshEnvironment.linked", { count: summary.changes.length }));
      if (summary.errors.length > 0) toastErr(summary.errors.join("\n"));
      setOpen(false);
      await refresh();
    } catch (cause) {
      toastErr(cause instanceof Error ? cause.message : String(cause));
    } finally {
      setBusy(false);
    }
  };

  const decline = async () => {
    try {
      await dshService.decline();
      await refresh();
    } catch (cause) {
      toastErr(cause instanceof Error ? cause.message : String(cause));
    }
    setOpen(false);
  };

  return (
    <Dialog open={open} onOpenChange={setOpen}>
      <DialogContent data-testid="dsh-link-dialog" className="sm:max-w-md">
        <DialogHeader>
          <DialogTitle>{t("dshEnvironment.promptTitle")}</DialogTitle>
          <DialogDescription>{t("dshEnvironment.promptDesc", { path: info.userHome })}</DialogDescription>
        </DialogHeader>
        <p className="text-xs text-[var(--app-text-tertiary)]">{t("dshEnvironment.promptDetail")}</p>
        <DialogFooter>
          <Button type="button" variant="ghost" disabled={busy} onClick={() => void decline()}>
            {t("dshEnvironment.decline")}
          </Button>
          <Button type="button" disabled={busy} onClick={() => void link()}>
            {busy ? t("dshEnvironment.linking") : t("dshEnvironment.link")}
          </Button>
        </DialogFooter>
      </DialogContent>
    </Dialog>
  );
}
