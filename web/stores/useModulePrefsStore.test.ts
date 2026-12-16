import { beforeEach, describe, expect, it } from "vitest";
import {
  createModulePreferencesForPreset,
  createDefaultModulePreferences,
  MODULE_PREFS_STORAGE_KEY,
  useModulePrefsStore,
} from "./useModulePrefsStore";

describe("useModulePrefsStore", () => {
  beforeEach(async () => {
    localStorage.clear();
    useModulePrefsStore.setState({
      preferences: createDefaultModulePreferences(),
    });
    await useModulePrefsStore.persist.rehydrate();
  });

  it("defaults modules to their registered enabled positions", () => {
    expect(useModulePrefsStore.getState().preferences).toEqual({
      workbench: { enabled: true, position: "activityBar" },
      ssh: { enabled: true, position: "activityBar" },
      orchestration: { enabled: true, position: "rightDock" },
      todo: { enabled: true, position: "activityBar" },
      aiPanel: { enabled: true, position: "rightDock", autoOpen: false, allowAiDialog: true },
      sessionHistory: { enabled: true, position: "rightDock" },
    });
  });

  it("builds full and minimal onboarding snapshots from registry metadata", () => {
    expect(createModulePreferencesForPreset("full")).toEqual(
      createDefaultModulePreferences(),
    );
    expect(createModulePreferencesForPreset("minimal")).toEqual({
      workbench: { enabled: false, position: "activityBar" },
      ssh: { enabled: false, position: "activityBar" },
      orchestration: { enabled: true, position: "rightDock" },
      todo: { enabled: false, position: "activityBar" },
      aiPanel: { enabled: false, position: "rightDock", autoOpen: false, allowAiDialog: true },
      sessionHistory: { enabled: false, position: "rightDock" },
    });
  });

  it("applies an onboarding preset as one persisted snapshot", () => {
    useModulePrefsStore.getState().applyPreset("minimal");

    expect(useModulePrefsStore.getState().preferences).toEqual(
      createModulePreferencesForPreset("minimal"),
    );
    expect(JSON.parse(localStorage.getItem(MODULE_PREFS_STORAGE_KEY) ?? "null")).toMatchObject({
      state: {
        preferences: createModulePreferencesForPreset("minimal"),
      },
    });
  });

  it("updates enabled and position independently so hidden does not mean disabled", () => {
    const store = useModulePrefsStore.getState();

    store.setPosition("todo", "hidden");
    expect(useModulePrefsStore.getState().preferences.todo).toEqual({
      enabled: true,
      position: "hidden",
    });

    useModulePrefsStore.getState().setEnabled("todo", false);
    expect(useModulePrefsStore.getState().preferences.todo).toEqual({
      enabled: false,
      position: "hidden",
    });
  });

  it("persists preference changes", () => {
    useModulePrefsStore.getState().setPosition("ssh", "rightDock");

    expect(JSON.parse(localStorage.getItem(MODULE_PREFS_STORAGE_KEY) ?? "null")).toMatchObject({
      state: {
        preferences: {
          ssh: { enabled: true, position: "rightDock" },
        },
      },
    });
  });

  it("keeps orchestration enabled in the right dock", () => {
    const store = useModulePrefsStore.getState();

    store.setEnabled("orchestration", false);
    store.setPosition("orchestration", "hidden");

    expect(useModulePrefsStore.getState().preferences.orchestration).toEqual({
      enabled: true,
      position: "rightDock",
    });
  });

  it("fills missing modules and rejects invalid persisted values during upgrades", async () => {
    localStorage.setItem(MODULE_PREFS_STORAGE_KEY, JSON.stringify({
      state: {
        preferences: {
          ssh: { enabled: false, position: "rightDock" },
          todo: { enabled: "yes", position: "somewhere" },
        },
      },
      version: 0,
    }));

    await useModulePrefsStore.persist.rehydrate();

    expect(useModulePrefsStore.getState().preferences).toEqual({
      // 新加的工作台模块：老数据里没有，按注册的默认位置出现，不动其他模块的位置。
      workbench: { enabled: true, position: "activityBar" },
      ssh: { enabled: false, position: "rightDock" },
      orchestration: { enabled: true, position: "rightDock" },
      todo: { enabled: true, position: "activityBar" },
      aiPanel: { enabled: true, position: "rightDock", autoOpen: false, allowAiDialog: true },
      sessionHistory: { enabled: true, position: "rightDock" },
    });
  });

  it("adds the workbench module with its default position for existing users without resetting others", async () => {
    localStorage.setItem(MODULE_PREFS_STORAGE_KEY, JSON.stringify({
      state: {
        preferences: {
          ssh: { enabled: true, position: "rightDock" },
          orchestration: { enabled: true, position: "rightDock" },
          todo: { enabled: true, position: "hidden" },
          aiPanel: { enabled: false, position: "rightDock", autoOpen: true, allowAiDialog: false },
          sessionHistory: { enabled: true, position: "activityBar" },
        },
      },
      version: 1,
    }));

    await useModulePrefsStore.persist.rehydrate();

    expect(useModulePrefsStore.getState().preferences).toEqual({
      workbench: { enabled: true, position: "activityBar" },
      ssh: { enabled: true, position: "rightDock" },
      orchestration: { enabled: true, position: "rightDock" },
      todo: { enabled: true, position: "hidden" },
      aiPanel: { enabled: false, position: "rightDock", autoOpen: true, allowAiDialog: false },
      sessionHistory: { enabled: true, position: "activityBar" },
    });
  });

  it("merges the legacy devices module into the ssh (Devices) module on upgrade", async () => {
    localStorage.setItem(MODULE_PREFS_STORAGE_KEY, JSON.stringify({
      state: {
        preferences: {
          ssh: { enabled: false, position: "activityBar" },
          devices: { enabled: true, position: "activityBar" },
        },
      },
      version: 1,
    }));

    await useModulePrefsStore.persist.rehydrate();

    const preferences = useModulePrefsStore.getState().preferences as Record<string, unknown>;
    // 旧「设备」可见而「SSH 机器」被关：合并后的入口留在活动栏
    expect(preferences.ssh).toEqual({ enabled: true, position: "activityBar" });
    expect(preferences.devices).toBeUndefined();
  });

  it("keeps the ssh placement when the legacy devices module was hidden", async () => {
    localStorage.setItem(MODULE_PREFS_STORAGE_KEY, JSON.stringify({
      state: {
        preferences: {
          ssh: { enabled: true, position: "rightDock" },
          devices: { enabled: true, position: "hidden" },
        },
      },
      version: 1,
    }));

    await useModulePrefsStore.persist.rehydrate();

    expect(useModulePrefsStore.getState().preferences.ssh).toEqual({ enabled: true, position: "rightDock" });
  });

  it("moves existing orchestration preferences from the activity bar to the right dock", async () => {
    localStorage.setItem(MODULE_PREFS_STORAGE_KEY, JSON.stringify({
      state: {
        preferences: {
          orchestration: { enabled: true, position: "activityBar" },
        },
      },
      version: 0,
    }));

    await useModulePrefsStore.persist.rehydrate();

    expect(useModulePrefsStore.getState().preferences.orchestration).toEqual({
      enabled: true,
      position: "rightDock",
    });
  });

  it("persists the AI panel auto-open preference independently", () => {
    useModulePrefsStore.getState().setAutoOpen("aiPanel", true);

    expect(useModulePrefsStore.getState().preferences.aiPanel).toEqual({
      enabled: true,
      position: "rightDock",
      autoOpen: true,
      allowAiDialog: true,
    });
  });

  it("keeps the AI popup permission on for users persisted before it existed", async () => {
    localStorage.setItem(MODULE_PREFS_STORAGE_KEY, JSON.stringify({
      state: { preferences: { aiPanel: { enabled: true, position: "rightDock", autoOpen: false } } },
      version: 0,
    }));
    await useModulePrefsStore.persist.rehydrate();

    expect(useModulePrefsStore.getState().preferences.aiPanel).toEqual({
      enabled: true,
      position: "rightDock",
      autoOpen: false,
      allowAiDialog: true,
    });
  });
});
