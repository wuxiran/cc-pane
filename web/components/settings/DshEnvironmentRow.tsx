// 设置 → CLI 启动命令 下的 DeepSeek Harness 一行：显示托管 home 与用户环境的关联状态，
// 没关联（或启动时选了「不用」）的用户在这里补一次关联；已关联则可手动立即同步。
import { useState } from "react";
import { useTranslation } from "react-i18next";
import { Button } from "@/components/ui/button";
import { Badge } from "@/components/ui/badge";
import { toastErr, toastOk } from "@/lib/feedback";
import { useDshEnvironment } from "@/hooks/useDshEnvironment";
import { dshService } from "@/services/dshService";
import { SettingsRow, SettingsValue } from "./layout";

export default function DshEnvironmentRow() {
  const { t } = useTranslation("settings");
  const { info, refresh } = useDshEnvironment();
  const [busy, setBusy] = useState(false);
  if (!info) return null;

  const linked = info.link === "linked";
  const run = async () => {
    setBusy(true);
    try {
      const summary = await dshService.link();
      toastOk(t(linked ? "dshEnvironment.synced" : "dshEnvironment.linked", { count: summary.changes.length }));
      if (summary.errors.length > 0) toastErr(summary.errors.join("\n"));
      await refresh();
    } catch (cause) {
      toastErr(cause instanceof Error ? cause.message : String(cause));
    } finally {
      setBusy(false);
    }
  };

  return (
    <SettingsRow
      title={(
        <span className="flex min-w-0 items-center gap-2">
          <span className="truncate">{t("dshEnvironment.title")}</span>
          <Badge variant={linked ? "secondary" : "outline"} className="rounded-md">
            {info.userHome ? t(`dshEnvironment.state.${info.link}`) : t("dshEnvironment.state.notFound")}
          </Badge>
        </span>
      )}
      description={info.userHome
        ? t("dshEnvironment.rowDesc", { path: info.userHome })
        : t("dshEnvironment.rowDescNotFound")}
      control={info.userHome ? (
        <Button type="button" size="sm" variant="secondary" disabled={busy} data-testid="dsh-link-button"
          onClick={() => void run()}>
          {busy ? t("dshEnvironment.linking") : linked ? t("dshEnvironment.syncNow") : t("dshEnvironment.link")}
        </Button>
      ) : undefined}
    >
      <SettingsValue title={info.managedHome}>{t("dshEnvironment.managedHome", { path: info.managedHome })}</SettingsValue>
    </SettingsRow>
  );
}
