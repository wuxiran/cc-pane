// 状态栏上的「这个会话实际是用什么启动的」：启动程序 + 配置目录，悬停看完整路径。
// 取的是启动时记下的事实，不是当前设置：改了全局启动命令，已经在跑的会话仍显示原来的。
import { useEffect, useState } from "react";
import { useTranslation } from "react-i18next";
import { Tooltip, TooltipContent, TooltipTrigger } from "@/components/ui/tooltip";
import type { ActiveTerminalContext } from "@/hooks/useActiveTerminalSession";
import { useSensitive } from "@/hooks/useSensitive";
import { sessionLaunchEnvService, type SessionLaunchEnv } from "@/services/sessionLaunchEnvService";
import { useTerminalStatusStore } from "@/stores";
import { compactConfigDir, homeRelativePath } from "@/utils/configDirLabel";

interface LaunchEnvIndicatorProps {
  terminalContext: ActiveTerminalContext;
  enabled?: boolean;
}

function useSessionLaunchEnv(sessionId: string | null, enabled: boolean): SessionLaunchEnv | null {
  const [loaded, setLoaded] = useState<{ sessionId: string; env: SessionLaunchEnv | null } | null>(null);
  const env = loaded && loaded.sessionId === sessionId ? loaded.env : null;
  // 配置目录要等 CLI 写出会话记录才能确认；确认之前，状态每变一次就再问一次。
  const status = useTerminalStatusStore((state) => (sessionId ? state.statusMap.get(sessionId)?.status : undefined));
  const settled = env?.configDirObserved === true;

  useEffect(() => {
    if (!enabled || !sessionId || settled) return;
    let cancelled = false;
    void sessionLaunchEnvService.get(sessionId).then((next) => {
      if (!cancelled) setLoaded({ sessionId, env: next });
    });
    return () => {
      cancelled = true;
    };
  }, [enabled, sessionId, settled, status]);

  return env;
}

export default function LaunchEnvIndicator({ terminalContext, enabled = true }: LaunchEnvIndicatorProps) {
  const { t } = useTranslation("panes");
  const mask = useSensitive();
  const isCli = Boolean(terminalContext.cliTool && terminalContext.cliTool !== "none");
  const env = useSessionLaunchEnv(isCli ? terminalContext.sessionId : null, enabled);
  if (!env) return null;

  const configDir = env.configDir || null;
  // 启动程序就是 CLI 本身时前面已经写了名字，不重复。
  const launcher = env.launcher.toLowerCase() === terminalContext.cliTool ? null : env.launcher;
  const label = [launcher, configDir ? mask(compactConfigDir(configDir)) : null].filter(Boolean).join(" · ");
  if (!label) return null;

  return (
    <Tooltip>
      <TooltipTrigger asChild>
        <span
          tabIndex={0}
          data-testid="launch-env-indicator"
          aria-label={t("launchEnvAria", { value: label })}
          className="min-w-0 max-w-60 shrink truncate rounded text-[var(--app-text-tertiary)] focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-[var(--app-accent)]"
        >
          {label}
        </span>
      </TooltipTrigger>
      <TooltipContent side="top" className="max-w-96 text-left">
        <dl data-testid="launch-env-tooltip" className="grid grid-cols-[auto_1fr] gap-x-2 gap-y-0.5">
          <dt className="opacity-70">{t("launchEnvLauncher")}</dt>
          <dd className="break-all">{mask(homeRelativePath(env.command))}</dd>
          <dt className="opacity-70">{t("launchEnvConfigDir")}</dt>
          <dd className="break-all">{configDir ? mask(homeRelativePath(configDir)) : t("launchEnvConfigDirUnknown")}</dd>
        </dl>
      </TooltipContent>
    </Tooltip>
  );
}
