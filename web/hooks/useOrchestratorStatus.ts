import { useEffect, useState } from "react";
import { mcpService } from "@/services";
import type { OrchestratorStatus } from "@/types";

export function useOrchestratorStatus(): OrchestratorStatus | null {
  const [status, setStatus] = useState<OrchestratorStatus | null>(null);

  useEffect(() => {
    let cancelled = false;
    let revision = 0;
    let poll: ReturnType<typeof setTimeout> | undefined;
    const refresh = async () => {
      const before = revision;
      try {
        const current = await mcpService.getOrchestratorStatus();
        if (!cancelled && before === revision) setStatus(current);
      } catch (error) {
        console.error("[orchestrator] Failed to refresh host status", error);
      } finally {
        if (!cancelled) poll = setTimeout(refresh, 5000);
      }
    };
    let unlisten: (() => void) | undefined;

    void (async () => {
      try {
        const stopListening = await mcpService.onOrchestratorStatusChanged((nextStatus) => {
          revision += 1;
          if (!cancelled) setStatus(nextStatus);
        });
        if (cancelled) {
          stopListening();
          return;
        }
        unlisten = stopListening;

        const before = revision;
        const currentStatus = await mcpService.getOrchestratorStatus();
        if (!cancelled && before === 0 && revision === 0) setStatus(currentStatus);
        // A daemon handover need not produce a local desktop bind event.
        if (!cancelled && currentStatus?.coordinated) poll = setTimeout(refresh, 5000);
      } catch (error) {
        console.error("[orchestrator] Failed to observe service status", error);
      }
    })();

    return () => {
      cancelled = true;
      if (poll !== undefined) clearTimeout(poll);
      unlisten?.();
    };
  }, []);

  return status;
}

export default useOrchestratorStatus;
