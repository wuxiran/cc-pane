import { Suspense } from "react";
import { isTauriRuntime } from "@/services/runtime";
import type { SettingsDraft } from "./settingsDraft";
import type { SettingsPaneId } from "./settingsRegistry";
import { lazyWithRetry } from "@/lib/lazyRetry";
import ErrorBoundary from "@/components/ErrorBoundary";

const AboutSection = lazyWithRetry(() => import("./AboutSection"), "AboutSection");
const AdvancedOptionsSection = lazyWithRetry(() => import("./AdvancedOptionsSection"), "AdvancedOptionsSection");
const AiToolDefaultsSection = lazyWithRetry(() => import("./AiToolDefaultsSection"), "AiToolDefaultsSection");
const BackgroundServicesSection = lazyWithRetry(() => import("./BackgroundServicesSection"), "BackgroundServicesSection");
const OnboardingRestartSection = lazyWithRetry(() => import("./OnboardingRestartSection"), "OnboardingRestartSection");
const PerformanceDiagnosticsCard = lazyWithRetry(() => import("./PerformanceDiagnosticsCard"), "PerformanceDiagnosticsCard");
const TerminalDaemonSection = lazyWithRetry(() => import("./TerminalDaemonSection"), "TerminalDaemonSection");
const AgentChatSection = lazyWithRetry(() => import("./AgentChatSection"), "AgentChatSection");
const SetupGuideChecklist = lazyWithRetry(() => import("@/components/onboarding/SetupGuideChecklist"), "SetupGuideChecklist");
const BrowserImportSection = lazyWithRetry(() => import("./BrowserImportSection"), "BrowserImportSection");
const CCChanSettings = lazyWithRetry(() => import("./CCChanSettings"), "CCChanSettings");
const AccountDirsSection = lazyWithRetry(() => import("./AccountDirsSection"), "AccountDirsSection");
const CliLaunchersSection = lazyWithRetry(() => import("./CliLaunchersSection"), "CliLaunchersSection");
const DiskCleanupSection = lazyWithRetry(() => import("./diskCleanup/DiskCleanupSection"), "DiskCleanupSection");
const ExperimentalSection = lazyWithRetry(() => import("./ExperimentalSection"), "ExperimentalSection");
const PrivacySection = lazyWithRetry(() => import("./PrivacySection"), "PrivacySection");
const GeneralSection = lazyWithRetry(() => import("./GeneralSection"), "GeneralSection");
const ImSection = lazyWithRetry(() => import("./ImSection"), "ImSection");
const ModulesSection = lazyWithRetry(() => import("./ModulesSection"), "ModulesSection");
const NotificationSection = lazyWithRetry(() => import("./NotificationSection"), "NotificationSection");
const PerformanceSection = lazyWithRetry(() => import("./PerformanceSection"), "PerformanceSection");
const ProxySection = lazyWithRetry(() => import("./ProxySection"), "ProxySection");
const QuickCommandsSection = lazyWithRetry(() => import("./QuickCommandsSection"), "QuickCommandsSection");
const QuickTerminalSection = lazyWithRetry(() => import("./QuickTerminalSection"), "QuickTerminalSection");
const ScreenshotSection = lazyWithRetry(() => import("./ScreenshotSection"), "ScreenshotSection");
const ShortcutsSection = lazyWithRetry(() => import("./ShortcutsSection"), "ShortcutsSection");
const TerminalSection = lazyWithRetry(() => import("./TerminalSection"), "TerminalSection");
const ThemeSection = lazyWithRetry(() => import("./ThemeSection"), "ThemeSection");
const VoiceSection = lazyWithRetry(() => import("./VoiceSection"), "VoiceSection");
const WallpaperSection = lazyWithRetry(() => import("./WallpaperSection"), "WallpaperSection");
const WebAccessSection = lazyWithRetry(() => import("./WebAccessSection"), "WebAccessSection");

interface SettingsPaneContentProps {
  paneId: SettingsPaneId;
  draft: SettingsDraft;
  updateDraft: (next: SettingsDraft) => void;
}

function Pane({ paneId, draft, updateDraft }: SettingsPaneContentProps) {
  const onGeneralChange = (general: SettingsDraft["general"]) => updateDraft({ ...draft, general });
  switch (paneId) {
    case "setup-guide":
      return (
        <>
          <OnboardingRestartSection value={draft.general} onChange={(general) => updateDraft({ ...draft, general })} />
          <SetupGuideChecklist />
        </>
      );
    case "general":
      return (
        <GeneralSection
          value={draft.general}
          onChange={onGeneralChange}
          localHistoryEnabled={draft.localHistory.enabled}
          onLocalHistoryEnabledChange={(enabled) =>
            updateDraft({ ...draft, localHistory: { enabled } })
          }
          updateNotifyEnabled={draft.update.notifyEnabled}
          onUpdateNotifyEnabledChange={(notifyEnabled) =>
            updateDraft({ ...draft, update: { ...draft.update, notifyEnabled } })
          }
          featureTipsEnabled={draft.tips.enabled}
          onFeatureTipsEnabledChange={(enabled) =>
            updateDraft({ ...draft, tips: { ...draft.tips, enabled } })
          }
        />
      );
    case "ai-defaults":
      return <AiToolDefaultsSection value={draft.general} onChange={onGeneralChange} />;
    case "advanced-options":
      return <AdvancedOptionsSection value={draft.general} onChange={onGeneralChange} />;
    case "performance-records":
      return <PerformanceDiagnosticsCard />;
    case "disk-cleanup":
      return <DiskCleanupSection />;
    case "terminal-daemon":
      return <TerminalDaemonSection value={draft.terminal} onChange={(terminal) => updateDraft({ ...draft, terminal })} />;
    case "background-services":
      return <BackgroundServicesSection value={draft.orchestrator} onChange={(orchestrator) => updateDraft({ ...draft, orchestrator })} />;
    case "theme":
      return <ThemeSection view="theme" value={draft.theme} onChange={(theme) => updateDraft({ ...draft, theme })} />;
    case "theme-shape":
      return <ThemeSection view="shape" value={draft.theme} onChange={(theme) => updateDraft({ ...draft, theme })} />;
    case "notification":
      return <NotificationSection value={draft.notification} onChange={(notification) => updateDraft({ ...draft, notification })} />;
    case "im-bridge":
      return <ImSection value={draft.im} onChange={(im) => updateDraft({ ...draft, im })} />;
    case "modules":
      return <ModulesSection />;
    case "web-access":
      return (
        <WebAccessSection
          value={draft.webAccess}
          onChange={(webAccess) => updateDraft({ ...draft, webAccess })}
        />
      );
    case "browser":
      return <BrowserImportSection />;
    case "cli-launchers":
      return (
        <>
          <CliLaunchersSection value={draft.cliLaunchers} onChange={(cliLaunchers) => updateDraft({ ...draft, cliLaunchers })} />
          <AccountDirsSection value={draft.accountDirs} onChange={(accountDirs) => updateDraft({ ...draft, accountDirs })} />
        </>
      );
    case "agent-chat":
      return (
        <AgentChatSection
          value={draft.agentChat ?? { codexForceAcp: false }}
          onChange={(agentChat) => updateDraft({ ...draft, agentChat })}
        />
      );
    case "proxy":
      return <ProxySection value={draft.proxy} onChange={(proxy) => updateDraft({ ...draft, proxy })} />;
    case "quick-commands":
      return <QuickCommandsSection />;
    case "terminal":
      return (
        <TerminalSection
          value={draft.terminal}
          onChange={(terminal) => updateDraft({ ...draft, terminal })}
          showSystemResources={draft.general.showSystemResources ?? true}
          onShowSystemResourcesChange={(showSystemResources) => onGeneralChange({ ...draft.general, showSystemResources })}
        />
      );
    case "performance":
      return (
        <PerformanceSection
          value={draft.performance}
          onChange={(performance) => updateDraft({ ...draft, performance })}
          terminal={draft.terminal}
          onTerminalChange={(terminal) => updateDraft({ ...draft, terminal })}
        />
      );
    case "quick-terminal":
      return <QuickTerminalSection value={draft.quickTerminal} onChange={(quickTerminal) => updateDraft({ ...draft, quickTerminal })} />;
    case "voice":
      return <VoiceSection value={draft.voice} onChange={(voice) => updateDraft({ ...draft, voice })} />;
    case "ccchan":
      return <CCChanSettings value={draft.ccchan} onChange={(ccchan) => updateDraft({ ...draft, ccchan })} />;
    case "shortcuts":
      return <ShortcutsSection value={draft.shortcuts} onChange={(shortcuts) => updateDraft({ ...draft, shortcuts })} />;
    case "screenshot":
      return <ScreenshotSection value={draft.screenshot} onChange={(screenshot) => updateDraft({ ...draft, screenshot })} />;
    case "wallpaper":
      return isTauriRuntime()
        ? <WallpaperSection value={draft.wallpaper} onChange={(wallpaper) => updateDraft({ ...draft, wallpaper })} />
        : null;
    case "about":
      return <AboutSection />;
    case "privacy":
      return <PrivacySection value={draft.privacy} onChange={(privacy) => updateDraft({ ...draft, privacy })} />;
    case "experimental":
      return <ExperimentalSection />;
  }
}

interface SettingsPaneContentRenderProps extends SettingsPaneContentProps {
  /** 多分区页里的分区头（单分区页由页标题承担，不重复）。 */
  paneTitle?: string;
  paneDescription?: string;
}

/** 多分区页里每个分区的统一分区头：比 SettingsSection 的小标题高一级。 */
function SettingsPaneHeader({ id, title, description }: { id: string; title: string; description?: string }) {
  return (
    <header className="flex flex-col gap-0.5 px-1" data-testid="settings-pane-header">
      <h2 id={id} className="text-[length:var(--text-title)] font-semibold leading-6 text-[var(--app-text-primary)]">
        {title}
      </h2>
      {description ? (
        <p className="m-0 text-[length:var(--text-small)] leading-5 text-[var(--app-text-tertiary)]">{description}</p>
      ) : null}
    </header>
  );
}

export default function SettingsPaneContent({ paneTitle, paneDescription, ...props }: SettingsPaneContentRenderProps) {
  const headingId = `settings-pane-${props.paneId}-title`;
  return (
    <section
      data-settings-section={`${props.paneId}-root`}
      data-settings-pane={props.paneId}
      aria-labelledby={paneTitle ? headingId : undefined}
      className={paneTitle ? "flex scroll-m-8 flex-col gap-3 pt-3 first:pt-0" : "flex scroll-m-8 flex-col"}
    >
      {paneTitle ? <SettingsPaneHeader id={headingId} title={paneTitle} description={paneDescription} /> : null}
      <div className="flex flex-col gap-7">
        {/* 分片取回失败只应炸掉这一个设置分区。没有这层边界时，throw 会一路冒泡到
            App.tsx 顶层的 ErrorBoundary，把整个窗口换成错误页——用户看到的是「应用挂了」，
            而实际只是某个设置分区没加载出来。 */}
        <ErrorBoundary key={props.paneId}>
          <Suspense fallback={null}>
            <Pane {...props} />
          </Suspense>
        </ErrorBoundary>
      </div>
    </section>
  );
}
