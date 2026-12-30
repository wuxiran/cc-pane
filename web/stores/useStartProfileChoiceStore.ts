import { create } from "zustand";
import { persist } from "zustand/middleware";

/**
 * 「开始」胶囊上选定的运行配置（只存本机界面偏好，不改全局默认配置）。
 *
 * key 带上项目 / 工作空间绑定的配置 id：在没绑定的地方选的，不会盖掉别处的绑定。
 */
interface StartProfileChoiceState {
  choices: Record<string, string>;
  /** profileId 为空 = 恢复跟随绑定 / 默认配置 */
  choose: (key: string, profileId?: string) => void;
}

export const startProfileChoiceKey = (cliTool: string, boundProfileId?: string) => `${cliTool}|${boundProfileId ?? ""}`;

export const useStartProfileChoiceStore = create<StartProfileChoiceState>()(persist((set) => ({
  choices: {},
  choose: (key, profileId) => set((state) => {
    const choices = { ...state.choices };
    if (profileId) choices[key] = profileId;
    else delete choices[key];
    return { choices };
  }),
}), { name: "cc-panes-start-profile-choices" }));
