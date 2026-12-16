// MainApp 晚段生命周期 effects（从 App.tsx 原样搬出，勿在此做行为改动）。
// effect 顺序与原 App.tsx 一致：初始化 → 主题同步 → 历史 touch → Ctrl+E →
// popup 关闭通知 → popup 销毁兜底。
import { useCallback, useEffect, useState } from "react";
import {
  usePanesStore,
  useThemeStore,
  useTerminalStatusStore,
  useNotificationStore,
  useSettingsStore,
  useLaunchProfilesStore,
  useResourceStatsStore,
  useEnvironmentStore,
  useDialogStore,
} from "@/stores";
import {
  historyService,
  checkUpdateSilent,
  markTabReclaimed as popupMarkReclaimed,
  getPoppedTabs,
} from "@/services";
import { isTauriRuntime, listenIfTauri } from "@/services/runtime";
import { waitForDesktopRuntime } from "@/utils/desktopRuntime";
import { logRestoreReport } from "@/utils/restoreReport";
import { useRestoreReportStore } from "@/stores/useRestoreReportStore";
import { waitForTerminalRestoreBarrier } from "@/services/terminalRestoreBarrier";
import { shouldOpenOnboarding } from "@/utils/onboardingStartup";
import i18n from "@/i18n";

export function useAppLifecycleLate(): {
  recentFilesOpen: boolean;
  closeRecentFiles: () => void;
} {
  const themeMode = useSettingsStore((s) => s.settings?.theme.mode);
  const themeShape = useSettingsStore((s) => s.settings?.theme.shape);

  // RecentFilesPicker 状态
  const [recentFilesOpen, setRecentFilesOpen] = useState(false);
  const closeRecentFiles = useCallback(() => setRecentFilesOpen(false), []);

  // 初始化设置 + TerminalStatusStore。桌面等待 IPC；Web 直接走 HTTP adapters。
  useEffect(() => {
    let cancelled = false;
    waitForDesktopRuntime().then(async (ready) => {
      if (cancelled || (isTauriRuntime() && !ready)) return;
      await useSettingsStore.getState().loadSettings();
      if (cancelled) return;
      // 从 Settings 同步语言到 i18n
      const lang = useSettingsStore.getState().settings?.general.language;
      if (lang && lang !== i18n.language) {
        i18n.changeLanguage(lang);
      }
      useTerminalStatusStore.getState().init();
      useNotificationStore.getState().init().catch(console.error);
      if (isTauriRuntime()) {
        useResourceStatsStore.getState().init();
      }
      useEnvironmentStore.getState().init();
      useLaunchProfilesStore.getState().load().catch(console.error);
      // 等启动认领/重建屏障完成后再报告，避免把稍后会热接管的 leaf 误报为 resumed。
      // 按 leaf 把恢复模式和 resumeId 绑定状态写入应用日志（[restore-report]），
      // 并把汇总交给 store —— 该恢复却缺 id 的 leaf 会触发 RestoreRegressionBanner。
      // 只写日志没人看得到：那次三天 100% 未绑定就是这么漏过去的（docs/69）。
      await waitForTerminalRestoreBarrier();
      if (cancelled) return;
      const summary = await logRestoreReport();
      if (!cancelled) useRestoreReportStore.getState().setSummary(summary);
      // 应用启动后静默检查更新（仅写入 store，不弹窗）
      if (isTauriRuntime()) {
        checkUpdateSilent().catch(console.error);
      }
      const loadedSettings = useSettingsStore.getState().settings;
      if (shouldOpenOnboarding(loadedSettings?.general ?? null)) {
        useDialogStore.getState().openOnboarding();
      }
    });
    return () => {
      cancelled = true;
      useTerminalStatusStore.getState().cleanup();
      useNotificationStore.getState().cleanup();
      useResourceStatsStore.getState().cleanup();
    };
  }, []);

  useEffect(() => {
    useThemeStore.getState().setThemeMode(themeMode);
  }, [themeMode]);

  useEffect(() => {
    if (themeShape) {
      useThemeStore.getState().setThemeShape(themeShape);
    }
  }, [themeShape]);

  // 重启时为 rehydrated Claude tabs touch 历史记录时间戳
  useEffect(() => {
    waitForDesktopRuntime().then((ready) => {
      if (isTauriRuntime() && !ready) return;
      const allPanels = usePanesStore.getState().allPanelsAcrossLayouts();
      for (const panel of allPanels) {
        for (const tab of panel.tabs) {
          if (tab.resumeId && tab.resumeId !== "new" && tab.launchClaude) {
            historyService.touchBySessionId(tab.resumeId).then((id) => {
              if (id !== null) {
                window.dispatchEvent(new CustomEvent('cc-panes:history-updated'));
              }
            }).catch(console.error);
          }
        }
      }
    });
  }, []);

  // Ctrl+E 全局快捷键（最近文件）
  useEffect(() => {
    const handleKeyDown = (e: KeyboardEvent) => {
      if ((e.ctrlKey || e.metaKey) && e.key === "e") {
        e.preventDefault();
        setRecentFilesOpen((prev) => !prev);
      }
    };
    window.addEventListener("keydown", handleKeyDown);
    return () => window.removeEventListener("keydown", handleKeyDown);
  }, []);

  // 监听 Rust 侧 popup 窗口**已销毁**通知（on_window_event 的 WindowEvent::Destroyed 发射）。
  // 不能在 popup-window-closing（CloseRequested）时回收：那只是关闭请求，弹出窗口里的终端
  // 视图还挂着，此时主窗口重挂会让两边同挂一条 PTY。
  useEffect(() => {
    let cancelled = false;
    let unlisten: (() => void) | null = null;
    listenIfTauri<string>("popup-window-destroyed", (e) => {
      if (cancelled) return;
      const label = e.payload;
      const poppedTabs = getPoppedTabs();
      for (const [tabId, windowLabel] of poppedTabs) {
        if (windowLabel === label) {
          usePanesStore.getState().markTabReclaimed(tabId);
          popupMarkReclaimed(tabId);
          break;
        }
      }
    }).then((fn) => {
      if (cancelled) {
        fn();
      } else {
        unlisten = fn;
      }
    });
    return () => {
      cancelled = true;
      unlisten?.();
    };
  }, []);

  // Fallback: 监听 popup 窗口销毁事件，防止 reclaim 事件丢失
  useEffect(() => {
    let cancelled = false;
    let unlisten: (() => void) | null = null;
    listenIfTauri<{ label: string }>("tauri://window-destroyed", (e) => {
      if (cancelled) return;
      const label = (e.payload as { label?: string })?.label ?? "";
      if (!label.startsWith("popup-")) return;
      // 从 popupWindowService 的映射中查找对应的 tabId
      const poppedTabs = getPoppedTabs();
      for (const [tabId, windowLabel] of poppedTabs) {
        if (windowLabel === label) {
          console.info(`[popup-fallback] Window ${label} destroyed, reclaiming tab ${tabId}`);
          usePanesStore.getState().markTabReclaimed(tabId);
          popupMarkReclaimed(tabId);
          break;
        }
      }
    }).then((fn) => {
      if (cancelled) {
        fn();
      } else {
        unlisten = fn;
      }
    });
    return () => {
      cancelled = true;
      unlisten?.();
    };
  }, []);

  return { recentFilesOpen, closeRecentFiles };
}
