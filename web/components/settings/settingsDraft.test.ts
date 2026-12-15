import { describe, expect, it, vi } from "vitest";
import { useSettingsStore } from "@/stores/useSettingsStore";
import { createSettingsDraft, resetSettingsSection } from "./settingsDraft";
import { applySettingsEdits, collectSettingsEdits } from "./settingsEdits";

// Match the settings store unit tests: draft reset needs defaults, not live services.
vi.mock("@/services", () => ({ settingsService: {} }));

function fixture() {
  const defaults = createSettingsDraft(useSettingsStore.getState().getDefaults());
  const draft = structuredClone(defaults);
  draft.terminal.fontSize = 27;
  draft.terminal.lowerSessionPriority = false;
  draft.terminal.keepAwakeWhileWorking = false;
  draft.terminal.sessionCpuWeight = 2;
  draft.performance.buildJobs = 7;
  return { defaults, draft };
}

describe("settings section reset ownership", () => {
  it("merges the first background opt-in with newer settings and resets all opt-ins", () => {
    const legacy = structuredClone(useSettingsStore.getState().getDefaults());
    delete legacy.orchestrator.background;
    const before = createSettingsDraft(legacy);
    const edited = structuredClone(before);
    edited.orchestrator.background = { acp: true };
    const edits = collectSettingsEdits(before, edited, 1);
    expect(edits).toEqual([{ path: ["orchestrator", "background", "acp"], value: true, revision: 1 }]);
    const latest = createSettingsDraft(legacy);
    latest.orchestrator.background = { sharedMcp: true };
    const saved = applySettingsEdits(latest, edits);
    expect(saved.orchestrator.background).toEqual({ acp: true, sharedMcp: true });
    expect(resetSettingsSection(saved, before, "web-access").orchestrator.background).toEqual({});
    expect(legacy.orchestrator.background).toBeUndefined();
  });

  it("resets both performance-backed and terminal-backed performance controls", () => {
    const { defaults, draft } = fixture();
    const next = resetSettingsSection(draft, defaults, "performance");
    expect(next.performance).toEqual(defaults.performance);
    expect(next.terminal.lowerSessionPriority).toBe(defaults.terminal.lowerSessionPriority);
    expect(next.terminal.keepAwakeWhileWorking).toBe(true);
    expect(next.terminal.sessionCpuWeight).toBe(defaults.terminal.sessionCpuWeight);
    expect(next.terminal.fontSize).toBe(27);
    expect(draft.terminal.sessionCpuWeight).toBe(2);
  });
  it("terminal reset preserves the policy owned by performance", () => {
    const { defaults, draft } = fixture();
    const next = resetSettingsSection(draft, defaults, "terminal");
    expect(next.terminal.fontSize).toBe(defaults.terminal.fontSize);
    expect(next.terminal.lowerSessionPriority).toBe(false);
    expect(next.terminal.keepAwakeWhileWorking).toBe(false);
    expect(next.terminal.sessionCpuWeight).toBe(2);
    expect(next.performance.buildJobs).toBe(7);
  });
});
