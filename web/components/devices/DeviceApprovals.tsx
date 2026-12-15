import { useEffect, useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import { ClipboardCheck, RefreshCw } from "lucide-react";
import { Button } from "@/components/ui/button";
import {
  Dialog, DialogContent, DialogDescription, DialogFooter, DialogHeader, DialogTitle,
} from "@/components/ui/dialog";
import { toast } from "@/components/ui/toast";
import {
  approveDeviceStage, getDevicePendingApprovals, type PendingDeviceApproval,
} from "@/services/deviceService";
import type { DeviceSummary } from "@/types/device";
import { getErrorCode } from "@/utils/errorTranslation";

function approvalError(error: unknown, submitting: boolean) {
  switch (getErrorCode(error)) {
    case "APPROVAL_STALE":
    case "INVALID_APPROVAL": return "stale";
    case "REMOTE_APPROVAL_DISABLED": return "disabled";
    case "DEVICE_APPROVAL_UNSUPPORTED": return "unsupported";
    case "DEVICE_TOKEN_REQUIRED":
    case "DEVICE_APPROVAL_FORBIDDEN": return "forbidden";
    case "HOST_UNAVAILABLE": return submitting ? "uncertain" : "unavailable";
    case "ORCHESTRATOR_HANDOVER": return "unavailable";
    default: return submitting ? "uncertain" : "offline";
  }
}

type Failure = ReturnType<typeof approvalError>;

// Read on demand. Never retain tickets in the device snapshot or replace the
// reviewed row with a newer version during confirmation.
export default function DeviceApprovals({ device }: { device: DeviceSummary }) {
  const { t } = useTranslation("sidebar");
  const [rows, setRows] = useState<PendingDeviceApproval[] | null>(null);
  const [review, setReview] = useState<PendingDeviceApproval | null>(null);
  const [failure, setFailure] = useState<Failure | null>(null);
  const [busy, setBusy] = useState(false);
  const generation = useRef(0);
  const submitting = useRef(false);

  // DeviceCard unmounts the section on disconnect/collapse. Ignore replies
  // from the old device and don't start a refresh after it has gone away.
  useEffect(() => () => { generation.current += 1; }, []);

  function invalidate(reason: Failure) {
    setRows(null);
    setReview(null);
    setFailure(reason);
  }

  useEffect(() => {
    if (busy || !rows?.length) return;
    const expires = Math.min(...rows.map((item) => item.expiresAtMs));
    const timer = window.setTimeout(() => invalidate("stale"), Math.max(0, expires - Date.now()));
    return () => window.clearTimeout(timer);
  }, [rows, busy]);

  async function refresh() {
    const current = ++generation.current;
    setBusy(true);
    setFailure(null);
    setReview(null);
    setRows(null);
    try {
      const pending = await getDevicePendingApprovals(device.id);
      if (generation.current === current) setRows(pending);
    } catch (error) {
      if (generation.current === current) invalidate(approvalError(error, false));
    } finally {
      if (generation.current === current) setBusy(false);
    }
  }

  async function confirmStage() {
    if (!review || submitting.current || busy) return;
    if (review.expiresAtMs <= Date.now()) {
      invalidate("stale");
      return;
    }
    submitting.current = true;
    const current = ++generation.current;
    setBusy(true);
    try {
      const receipt = await approveDeviceStage(device.id, review, true);
      const result = t(receipt.changed ? "devices.approvals.approved" : "devices.approvals.alreadyApproved");
      if (generation.current !== current) {
        toast.success(`${device.name} · ${result}`);
        return;
      }
      toast.success(result);
      await refresh();
    } catch (error) {
      if (generation.current === current) invalidate(approvalError(error, true));
      else toast.warning(`${device.name} · ${t("devices.approvals.uncertain")}`);
    } finally {
      submitting.current = false;
      if (generation.current === current) setBusy(false);
    }
  }

  return (
    <section aria-label={t("devices.approvals.heading")} className="text-[11px]">
      <button type="button" onClick={() => void refresh()} disabled={busy || !!review}
        className="flex w-full items-center gap-1.5 rounded py-1 text-[var(--app-text-secondary)] hover:text-[var(--app-text-primary)] disabled:opacity-60">
        <ClipboardCheck className="size-3.5" aria-hidden />
        <span>{t("devices.approvals.heading")}</span>
        {rows && <span className="tabular-nums">{rows.length}</span>}
        <span className="ml-auto">{rows || failure ? t("devices.refresh") : t("devices.approvals.view")}</span>
        <RefreshCw className={busy ? "size-3 animate-spin" : "size-3"} aria-hidden />
      </button>
      {failure && <p role="alert" className="py-1 text-[var(--app-status-warning)]">{t(`devices.approvals.${failure}`)}</p>}
      {rows?.length === 0 && <p role="status" className="text-[var(--app-text-tertiary)]">{t("devices.approvals.empty")}</p>}
      {rows?.map((item) => (
        <button key={item.approvalId} type="button" onClick={() => setReview(item)} disabled={busy}
          className="flex w-full items-center gap-2 rounded px-1 py-1 text-left hover:bg-[var(--app-active)]">
          <span className="min-w-0 flex-1">
            <bdi className="block truncate text-[var(--app-text-primary)]">{item.title}</bdi>
            <span className="block truncate text-[var(--app-text-tertiary)]">
              {t("devices.approvals.stage", { number: item.stageIndex + 1, tasks: item.taskCount })}
            </span>
          </span>
          <span className="shrink-0 text-[var(--app-text-secondary)]">{t("devices.approvals.review")}</span>
        </button>
      ))}
      {review && (
        <Dialog open onOpenChange={(open) => { if (!open && !busy) setReview(null); }}>
          <DialogContent showCloseButton={false} className="max-h-[85vh] overflow-y-auto">
            <DialogHeader>
              <DialogTitle className="break-words"><bdi>{review.title}</bdi></DialogTitle>
              <DialogDescription>{t("devices.approvals.warning")}</DialogDescription>
            </DialogHeader>
            <dl className="grid grid-cols-[auto_minmax(0,1fr)] gap-x-4 gap-y-2 text-sm [&_dd]:break-all [&_dt]:text-[var(--app-text-secondary)]">
              <dt>{t("devices.approvals.device")}</dt>
              <dd><bdi>{device.name}</bdi> · <bdi>{device.targetLabel}</bdi></dd>
              <dt>{t("devices.approvals.workflow")}</dt><dd><bdi>{review.workflowId}</bdi></dd>
              <dt>{t("devices.approvals.stageKey")}</dt>
              <dd><bdi>{review.stageKey}</bdi> · {t("devices.approvals.stage", { number: review.stageIndex + 1, tasks: review.taskCount })}</dd>
              <dt>{t("devices.approvals.updated")}</dt><dd>{new Date(review.workflowUpdatedAt).toLocaleString()}</dd>
              <dt>{t("devices.approvals.expires")}</dt><dd>{new Date(review.expiresAtMs).toLocaleString()}</dd>
            </dl>
            <DialogFooter>
              <Button type="button" variant="ghost" disabled={busy} onClick={() => setReview(null)}>
                {t("devices.dialog.cancel")}
              </Button>
              <Button type="button" disabled={busy} onClick={() => void confirmStage()}>
                {t(busy ? "devices.approvals.sending" : "devices.approvals.confirm")}
              </Button>
            </DialogFooter>
          </DialogContent>
        </Dialog>
      )}
    </section>
  );
}
