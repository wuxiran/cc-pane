import i18n from "i18next";
import { initReactI18next } from "react-i18next";

// zh-CN
import zhCommon from "./locales/zh-CN/common.json";
import zhSidebar from "./locales/zh-CN/sidebar.json";
import zhSettings from "./locales/zh-CN/settings.json";
import zhPanes from "./locales/zh-CN/panes.json";
import zhDialogs from "./locales/zh-CN/dialogs.json";
import zhErrors from "./locales/zh-CN/errors.json";
import zhShortcuts from "./locales/zh-CN/shortcuts.json";
import zhNotifications from "./locales/zh-CN/notifications.json";
import zhOnboarding from "./locales/zh-CN/onboarding.json";
import zhSpec from "./locales/zh-CN/spec.json";
import zhHome from "./locales/zh-CN/home.json";
import zhOrchestration from "./locales/zh-CN/orchestration.json";
import zhEditor from "./locales/zh-CN/editor.json";
import zhProviders from "./locales/zh-CN/providers.json";
import zhLauncher from "./locales/zh-CN/launcher.json";
import zhCcchan from "./locales/zh-CN/ccchan.json";
import zhSkillMarket from "./locales/zh-CN/skillMarket.json";
import zhMobile from "./locales/zh-CN/mobile.json";
import zhAgentRuntime from "./locales/zh-CN/agentRuntime.json";
import zhWorkbench from "./locales/zh-CN/workbench.json";
import zhTabSchedules from "./locales/zh-CN/tabSchedules.json";

// en
import enCommon from "./locales/en/common.json";
import enSidebar from "./locales/en/sidebar.json";
import enSettings from "./locales/en/settings.json";
import enPanes from "./locales/en/panes.json";
import enDialogs from "./locales/en/dialogs.json";
import enErrors from "./locales/en/errors.json";
import enShortcuts from "./locales/en/shortcuts.json";
import enNotifications from "./locales/en/notifications.json";
import enOnboarding from "./locales/en/onboarding.json";
import enSpec from "./locales/en/spec.json";
import enHome from "./locales/en/home.json";
import enOrchestration from "./locales/en/orchestration.json";
import enEditor from "./locales/en/editor.json";
import enProviders from "./locales/en/providers.json";
import enLauncher from "./locales/en/launcher.json";
import enCcchan from "./locales/en/ccchan.json";
import enSkillMarket from "./locales/en/skillMarket.json";
import enMobile from "./locales/en/mobile.json";
import enAgentRuntime from "./locales/en/agentRuntime.json";
import enWorkbench from "./locales/en/workbench.json";
import enTabSchedules from "./locales/en/tabSchedules.json";

export const defaultNS = "common";
export const resources = {
  "zh-CN": {
    common: zhCommon,
    sidebar: zhSidebar,
    settings: zhSettings,
    panes: zhPanes,
    dialogs: zhDialogs,
    errors: zhErrors,
    shortcuts: zhShortcuts,
    notifications: zhNotifications,
    onboarding: zhOnboarding,
    spec: zhSpec,
    home: zhHome,
    orchestration: zhOrchestration,
    editor: zhEditor,
    providers: zhProviders,
    launcher: zhLauncher,
    ccchan: zhCcchan,
	    skillMarket: zhSkillMarket,
    mobile: zhMobile,
    agentRuntime: zhAgentRuntime,
    workbench: zhWorkbench,
    tabSchedules: zhTabSchedules,
    // Entry-point labels stay eager; panel copy loads with the corresponding lazy chunk.
    review: { title: "审阅更改" },
    browserTools: { title: "Computer Use" },
  },
  en: {
    common: enCommon,
    sidebar: enSidebar,
    settings: enSettings,
    panes: enPanes,
    dialogs: enDialogs,
    errors: enErrors,
    shortcuts: enShortcuts,
    notifications: enNotifications,
    onboarding: enOnboarding,
    spec: enSpec,
    home: enHome,
    orchestration: enOrchestration,
    editor: enEditor,
    providers: enProviders,
    launcher: enLauncher,
    ccchan: enCcchan,
	    skillMarket: enSkillMarket,
    mobile: enMobile,
    agentRuntime: enAgentRuntime,
    workbench: enWorkbench,
    tabSchedules: enTabSchedules,
    review: { title: "Review changes" },
    browserTools: { title: "Computer Use" },
  },
} as const;

const LANG_STORAGE_KEY = "cc-panes-lang";
const savedLang = localStorage.getItem(LANG_STORAGE_KEY);

i18n.use(initReactI18next).init({
  resources,
  defaultNS,
  fallbackLng: "zh-CN",
  lng: savedLang || "zh-CN",
  interpolation: {
    escapeValue: false, // React 已自动处理 XSS
  },
});

// 语言切换时自动持久化
i18n.on("languageChanged", (lng) => {
  localStorage.setItem(LANG_STORAGE_KEY, lng);
});

export default i18n;
