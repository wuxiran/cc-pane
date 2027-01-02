// 会话「这一轮以错误结束」横幅（0.14.3）：Claude Code 的 StopFailure（API 错误：账号不可用 / 403、
// 限流…）把状态机推进 error，CLI 停在输入框上等人处理。横幅把恢复动作摆在眼前：
// 「重启会话」用当前运行配置原位重开并续接；账号不可用时同一份配置多半还会失败，
// 所以「切换运行配置」与之并列。两者与标签右键菜单走同一条原位重开路径。
// 横幅本身不拦截指针（下面的终端仍可选中 / 滚动），只有按钮接收点击。
import { useEffect } from "react";
import { AlertTriangle, ArrowLeftRight, RotateCw } from "lucide-react";
import { useTranslation } from "react-i18next";
import { Button } from "@/components/ui/button";
import {
  DropdownMenu,
  DropdownMenuContent,
  DropdownMenuItem,
  DropdownMenuTrigger,
} from "@/components/ui/dropdown-menu";
import { launchProfileDisplayName, profileMatchesCli } from "@/lib/launchProfileDisplay";
import { useTerminalStatusStore } from "@/stores";
import { useLaunchProfilesStore } from "@/stores/useLaunchProfilesStore";
import { handleError } from "@/utils/errorHandler";

interface SessionErrorBannerProps {
  tabId: string;
  sessionId: string;
  /** 这一格当前用的运行配置（切换菜单里标为当前、不可选）。 */
  currentProfileId?: string | null;
}

export default function SessionErrorBanner({ tabId, sessionId, currentProfileId }: SessionErrorBannerProps) {
  const { t } = useTranslation("panes");
  const status = useTerminalStatusStore((state) => state.statusMap.get(sessionId)?.status);
  const profiles = useLaunchProfilesStore((state) => state.profiles);
  const loaded = useLaunchProfilesStore((state) => state.loaded);
  const errored = status === "error";
  useEffect(() => {
    if (errored && !loaded) void useLaunchProfilesStore.getState().load();
  }, [errored, loaded]);
  if (!errored) return null;

  const choices = profiles.filter((profile) => profileMatchesCli(profile, "claude") && profile.id !== currentProfileId);
  const restart = () => {
    void import("@/hooks/relaunchClaudeTerminals")
      .then((m) => m.confirmAndRestartClaudeSession(tabId, sessionId))
      .catch((error) => handleError(error, "restart session"));
  };
  const switchTo = (profile: { id: string; name: string }) => {
    void import("@/hooks/relaunchClaudeTerminals")
      .then((m) => m.switchClaudeLaunchProfile(tabId, profile))
      .catch((error) => handleError(error, "switch launch profile"));
  };

  return (
    <div
      role="alert"
      data-testid="terminal-session-error-banner"
      className="pointer-events-none absolute left-3 top-3 z-[2] flex max-w-[calc(100%-1.5rem)] flex-wrap items-center gap-2 rounded px-2.5 py-1.5 text-xs"
      style={{
        top: "calc(var(--notch-bar-height, 0px) + 12px)",
        color: "var(--app-status-danger)",
        background: "var(--app-status-danger-bg)",
        border: "1px solid var(--app-status-danger)",
      }}
    >
      <AlertTriangle className="size-3.5 shrink-0" aria-hidden="true" />
      <span className="min-w-0 break-words" title={t("sessionErrorBannerHint")}>
        {t("sessionErrorBannerTitle")}
      </span>
      <Button
        type="button"
        size="xs"
        variant="outline"
        data-testid="terminal-session-restart-button"
        className="pointer-events-auto shrink-0"
        onClick={restart}
      >
        <RotateCw /> {t("restartSession")}
      </Button>
      {choices.length > 0 && (
        <DropdownMenu>
          <DropdownMenuTrigger asChild>
            <Button
              type="button"
              size="xs"
              variant="outline"
              data-testid="terminal-session-switch-profile-button"
              className="pointer-events-auto shrink-0"
            >
              <ArrowLeftRight /> {t("switchLaunchProfile")}
            </Button>
          </DropdownMenuTrigger>
          <DropdownMenuContent align="start" className="max-h-96 w-56 overflow-y-auto">
            {choices.map((profile) => {
              const name = launchProfileDisplayName(profile);
              return (
                <DropdownMenuItem key={profile.id} title={profile.name} onSelect={() => switchTo({ id: profile.id, name })}>
                  <span className="min-w-0 flex-1 truncate">{name}</span>
                </DropdownMenuItem>
              );
            })}
          </DropdownMenuContent>
        </DropdownMenu>
      )}
    </div>
  );
}
