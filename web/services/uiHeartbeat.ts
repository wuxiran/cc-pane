import { invokeIfTauri, isTauriRuntime } from "./runtime";

const HEARTBEAT_MS = 2_000;

/**
 * Tells the desktop process that this page's main thread is alive. When beats stop while the
 * page is visible, the desktop side records the hang by itself (performance_recorder/hang_watch.rs).
 */
export function startUiHeartbeat(): () => void {
  if (!isTauriRuntime()) return () => {};
  let timer: ReturnType<typeof setInterval> | undefined;
  let inFlight = false;
  const send = (visible: boolean) =>
    invokeIfTauri("record_ui_heartbeat", { visible }).catch(() => {}); // Diagnostics only.
  const beat = () => {
    if (inFlight) return; // Do not pile up calls while the desktop process is the one stuck.
    inFlight = true;
    void send(true).finally(() => { inFlight = false; });
  };
  const pause = () => {
    clearInterval(timer);
    timer = undefined;
    void send(false);
  };
  const sync = () => {
    if (document.hidden) { pause(); return; }
    clearInterval(timer);
    beat();
    timer = setInterval(beat, HEARTBEAT_MS);
  };
  sync();
  document.addEventListener("visibilitychange", sync);
  window.addEventListener("pageshow", sync);
  window.addEventListener("pagehide", pause);
  return () => {
    document.removeEventListener("visibilitychange", sync);
    window.removeEventListener("pageshow", sync);
    window.removeEventListener("pagehide", pause);
    pause();
  };
}
