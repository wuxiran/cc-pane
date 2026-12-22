import "@/i18n";
import { act, fireEvent, render, renderHook, screen } from "@testing-library/react";
import { invoke } from "@tauri-apps/api/core";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import * as runtime from "@/services/runtime";
import { useSettingsStore } from "@/stores/useSettingsStore";
import { mockTauriInvoke, resetTauriInvoke } from "@/test/utils/mockTauriInvoke";
import BackgroundCapabilitiesBlock from "./BackgroundCapabilitiesBlock";
import { createSettingsDraft, resetSettingsSection } from "./settingsDraft";
import { useSettingsAutosave } from "./useSettingsAutosave";
import { toastErr } from "@/lib/feedback";

// Keep the real settings client while excluding unrelated service startup hooks.
vi.mock("@/services", () => import("@/services/settingsService"));
vi.mock("@/lib/feedback", async (importOriginal) => ({
  ...(await importOriginal<typeof import("@/lib/feedback")>()),
  toastErr: vi.fn(),
}));

function BackgroundForm() {
  const { draft, updateDraft, flush } = useSettingsAutosave(true);
  return <>
    <BackgroundCapabilitiesBlock orchestrator={draft.orchestrator}
      onChange={(orchestrator) => updateDraft({ ...draft, orchestrator })} />
    <button type="button" onClick={() => void flush()}>flush</button>
  </>;
}

function writes() {
  return vi.mocked(invoke).mock.calls.filter(([name]) => name === "update_settings").map(([, args]) => args);
}

const getDefaults = () => useSettingsStore.getState().getDefaults();
const keys = [
  "acp", "preparedEngines", "bots", "web", "meshDiscovery", "im", "automations", "sharedMcp", "heavyJobs",
  "loginStartup", "remoteApproval",
];

describe("explicit background changes from settings to IPC", () => {
  beforeEach(() => {
    resetTauriInvoke();
    mockTauriInvoke({ update_settings: undefined });
    useSettingsStore.setState({ settings: getDefaults() });
  });
  afterEach(() => { vi.useRealTimers(); });

  it("round-trips all eleven switch edits from a legacy form and sends explicit revocations", async () => {
    render(<BackgroundForm />);
    const toggles = screen.getAllByRole("switch");
    expect(toggles).toHaveLength(11);
    for (const enabled of [true, false]) {
      for (const toggle of toggles) fireEvent.click(toggle);
      await act(async () => { fireEvent.click(screen.getByText("flush")); });
      const changes = Object.fromEntries(keys.map((key) => [key, enabled]));
      expect(writes()[enabled ? 0 : 1]).toMatchObject({ settings: { orchestrator: { background: changes } } });
      expect(writes()[enabled ? 0 : 1]).toHaveProperty("backgroundChanges", changes);
    }
  });

  it("does not re-grant an unrelated stale permission and adopts the authoritative saved settings", async () => {
    const stale = getDefaults();
    stale.orchestrator.background = { remoteApproval: true, loginStartup: true };
    useSettingsStore.setState({ settings: stale });
    const saved = getDefaults();
    saved.orchestrator.background = { acp: true, bots: true };
    mockTauriInvoke({ update_settings: saved });
    render(<BackgroundForm />);
    fireEvent.click(document.getElementById("orchestrator-background-acp")!);
    await act(async () => { fireEvent.click(screen.getByText("flush")); });
    expect(writes()[0]).toHaveProperty("backgroundChanges", { acp: true });
    expect(document.getElementById("orchestrator-background-remoteApproval")).not.toBeChecked();
    expect(document.getElementById("orchestrator-background-loginStartup")).not.toBeChecked();
    expect(document.getElementById("orchestrator-background-bots")).toBeChecked();
    expect(useSettingsStore.getState().settings?.orchestrator.background).toEqual(saved.orchestrator.background);
  });

  it("sends host and daemon changes separately and maps resets to effective defaults", async () => {
    const { result } = renderHook(() => useSettingsAutosave(true));
    act(() => {
      const { draft } = result.current;
      result.current.updateDraft({
        ...draft,
        orchestrator: { ...draft.orchestrator, host: "auto", background: { im: true, bots: false } },
        terminal: { ...draft.terminal, daemonEnabled: false },
      });
    });
    await act(async () => { await result.current.flush(); });
    expect(writes()[0]).toHaveProperty("backgroundChanges", { im: true, host: "auto", daemonEnabled: false });
    act(() => {
      const defaults = createSettingsDraft(getDefaults());
      result.current.updateDraft(resetSettingsSection(result.current.draft, defaults, "background-services"));
    });
    await act(async () => { await result.current.flush(); });
    expect(writes()[1]).toHaveProperty("backgroundChanges", { im: false, host: "desktop" });
    act(() => {
      result.current.updateDraft(resetSettingsSection(result.current.draft, createSettingsDraft(getDefaults()), "terminal-daemon"));
    });
    await act(async () => { await result.current.flush(); });
    expect(writes()[2]).toHaveProperty("backgroundChanges", { daemonEnabled: true });
  });

  it("serializes a revocation edited during the previous grant without re-sending unrelated grants", async () => {
    const initial = getDefaults();
    initial.orchestrator.background = { loginStartup: true };
    useSettingsStore.setState({ settings: initial });
    let finish!: () => void;
    const first = new Promise<void>((resolve) => { finish = resolve; });
    const committed = getDefaults();
    committed.orchestrator.background = { remoteApproval: true };
    vi.mocked(invoke).mockImplementationOnce(async () => { await first; return committed; });
    const { result } = renderHook(() => useSettingsAutosave(true));
    function edit(remoteApproval: boolean) {
      const { draft } = result.current;
      const background = { ...draft.orchestrator.background, remoteApproval };
      result.current.updateDraft({ ...draft, orchestrator: { ...draft.orchestrator, background } });
    }
    act(() => edit(true));
    const saving = result.current.flush();
    act(() => edit(false));
    expect(writes()).toHaveLength(1);
    await act(async () => { finish(); await saving; });
    expect(writes()).toHaveLength(2);
    expect(writes()[0]).toHaveProperty("backgroundChanges", { remoteApproval: true });
    expect(writes()[1]).toHaveProperty("backgroundChanges", { remoteApproval: false });
    expect(result.current.draft.orchestrator.background?.loginStartup).toBeUndefined();
  });

  it("preserves desktop-only preferences when Web resets its sections", async () => {
    const desktop = vi.spyOn(runtime, "isTauriRuntime").mockReturnValue(false);
    const defaults = createSettingsDraft(getDefaults());
    const initial = getDefaults();
    initial.orchestrator.host = "auto";
    initial.orchestrator.background = { acp: true };
    initial.terminal.daemonEnabled = false;
    initial.terminal.fontSize = 24;
    useSettingsStore.setState({ settings: initial });
    const save = vi.spyOn(useSettingsStore.getState(), "saveSettings").mockResolvedValueOnce();
    try {
      const { result } = renderHook(() => useSettingsAutosave(true));
      act(() => {
        const next = ["terminal", "terminal-daemon", "web-access", "background-services"] as const;
        result.current.updateDraft(next.reduce(
          (draft, paneId) => resetSettingsSection(draft, defaults, paneId),
          result.current.draft,
        ));
      });
      await act(async () => { await result.current.flush(); });
      expect(save).toHaveBeenCalledWith(expect.objectContaining({
        terminal: expect.objectContaining({ daemonEnabled: false, fontSize: defaults.terminal.fontSize }),
        orchestrator: expect.objectContaining({ host: "auto", background: { acp: true } }),
      }));
      expect(writes()).toHaveLength(0);
    } finally {
      save.mockRestore();
      desktop.mockRestore();
    }
  });

  it("omits the grant patch for reverted edits, unrelated saves and debounced font changes", async () => {
    vi.useFakeTimers();
    render(<BackgroundForm />);
    const toggle = document.getElementById("orchestrator-background-remoteApproval")!;
    fireEvent.click(toggle);
    fireEvent.click(toggle);
    await act(async () => { await vi.advanceTimersByTimeAsync(501); });
    const stale = getDefaults();
    stale.orchestrator.background = { remoteApproval: true };
    await act(async () => { await useSettingsStore.getState().saveSettings(stale); });
    const authoritative = getDefaults();
    authoritative.terminal.fontSize = 19;
    vi.mocked(invoke).mockResolvedValueOnce(authoritative);
    act(() => useSettingsStore.getState().setTerminalFontSize(19));
    await act(async () => { await vi.advanceTimersByTimeAsync(401); });
    expect(useSettingsStore.getState().settings?.orchestrator.background).toBeUndefined();
    expect(writes()).toHaveLength(3);
    for (const args of writes()) expect(args).not.toHaveProperty("backgroundChanges");
  });

  it("surfaces a coded login-startup rejection and does not mark the edit saved", async () => {
    vi.mocked(toastErr).mockClear();
    vi.mocked(invoke).mockRejectedValueOnce({
      code: "LOGIN_STARTUP_NONDEFAULT_PROFILE",
      message: "Login startup requires the default CC-Panes configuration directory.",
    });
    const { result } = renderHook(() => useSettingsAutosave(true));
    act(() => {
      const { draft } = result.current;
      const background = { ...draft.orchestrator.background, loginStartup: true };
      result.current.updateDraft({ ...draft, orchestrator: { ...draft.orchestrator, background } });
    });
    let ok = true;
    await act(async () => { ok = await result.current.flush(); });
    expect(ok).toBe(false);
    expect(result.current.lastSavedAt).toBeNull();
    expect(toastErr).toHaveBeenCalledTimes(1);
    const shown = String(vi.mocked(toastErr).mock.calls[0][0]);
    expect(shown).toContain("CCPANES_CONFIG_DIR");
    expect(shown).not.toContain("[object Object]");
    expect(useSettingsStore.getState().settings?.orchestrator.background?.loginStartup).toBeFalsy();
  });
});
