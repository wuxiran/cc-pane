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
    expect(resetSettingsSection(saved, before, "background-services").orchestrator.background).toEqual({});
    // 远程访问页只拥有 webAccess，不再连带重置编排器
    expect(resetSettingsSection(saved, before, "web-access").orchestrator.background).toEqual(saved.orchestrator.background);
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

  it("resets borrowed fields by UI ownership across pages", () => {
    const { defaults, draft } = fixture();
    draft.terminal.daemonEnabled = !defaults.terminal.daemonEnabled;
    draft.general.defaultCliTool = "codex";
    draft.general.showSystemResources = !(defaults.general.showSystemResources ?? true);
    draft.general.memoryDbPath = "/tmp/memory.db";
    draft.general.language = "en";

    // 常规页重置不碰搬到别处的字段
    const general = resetSettingsSection(draft, defaults, "general");
    expect(general.general.language).toBe(defaults.general.language);
    expect(general.general.defaultCliTool).toBe("codex");
    expect(general.general.showSystemResources).toBe(draft.general.showSystemResources);
    expect(general.general.memoryDbPath).toBe("/tmp/memory.db");

    // 各自的归属页重置自己的字段
    expect(resetSettingsSection(draft, defaults, "ai-defaults").general.defaultCliTool).toBe(defaults.general.defaultCliTool);
    expect(resetSettingsSection(draft, defaults, "ai-defaults").general.language).toBe("en");
    expect(resetSettingsSection(draft, defaults, "terminal").general.showSystemResources)
      .toBe(defaults.general.showSystemResources);
    expect(resetSettingsSection(draft, defaults, "advanced-options").general.memoryDbPath).toBe(defaults.general.memoryDbPath);

    // daemon 开关归后台服务页
    expect(resetSettingsSection(draft, defaults, "terminal").terminal.daemonEnabled).toBe(draft.terminal.daemonEnabled);
    const daemon = resetSettingsSection(draft, defaults, "terminal-daemon");
    expect(daemon.terminal.daemonEnabled).toBe(defaults.terminal.daemonEnabled);
    expect(daemon.terminal.fontSize).toBe(27);
  });
});
