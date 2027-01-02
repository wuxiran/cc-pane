import { useEffect } from "react";
import { toastErr, toastInfo, toastWarn } from "@/lib/feedback";
import { useTranslation } from "react-i18next";
import { listenWebviewIfTauri } from "@/services/runtime";
import { usePanesStore } from "@/stores/usePanesStore";
import { recoverFromDeadResume } from "./deadResumeRecovery";

/**
 * 能证明「resume 目标本身已不存在」的错误特征（后端 `wait_resume_diag` 的
 * matched_pattern）。只认这两条明确语义——`error` / `not found in` 之类的宽特征
 * 也可能是网络或配置错误，那种情况下原对话还在，撤掉 resume id 会让下次重启
 * 丢失对话，宁可再失败一次。
 */
const RESUME_TARGET_MISSING_PATTERNS = new Set(["no conversation found", "session not found"]);

export function isResumeTargetMissing(matchedPattern?: string): boolean {
  return Boolean(matchedPattern && RESUME_TARGET_MISSING_PATTERNS.has(matchedPattern.toLowerCase()));
}


/**
 * 后端 `terminal-launch-warning` 事件的载荷（见 cc-panes-core constants::events）。
 * kind：
 * - `profileMismatch`：显式选中的启动配置因 CLI/运行环境不匹配被静默回落，
 *   profile 级设置（如 YOLO）可能未生效。
 * - `orchestratorLoopbackWsl`：orchestrator 仅监听回环时启动了 WSL 会话，
 *   WSL 内 CLI 无法回连 ccpanes MCP。
 * - `codexResumeTargetMissing`：Codex 恢复目标在会话目录中不存在，已降级为新会话。
 * - `codexResumeCaptureExhausted`：resume 会话的 OSC 捕获耗尽（无 rollout 兜底），
 *   本次运行的新 resume id 不会被记录（docs/86 缺口 C）。
 * - `resumeLaunchFailed`：resume 启动后短时间内退出且输出命中错误特征
 *   （resume id 失效等）。此前只有后端 WARN 取证，前端表现为「标签一闪即空」
 *   零提示（docs/86 A4）。
 * - `nativeCliMissing`：WSL 发行版内没有原生 Linux 版 CLI（PATH 上只有 Windows shim），
 *   启动脚本 exit 127。后端已把这次启动记成 failed 并撤回预发 resume id；前端写
 *   leaf.launchFailure（持久化）并给出一行修复命令（`fixHint`）。
 * - `mcpNotInjected`：从项目文件读 MCP 的 CLI 启动目录不是已登记的项目 / 工作空间根
 *   （或是 `$HOME` / `/`），CC-Panes 拒绝往那里写配置，本次会话没有 MCP（`reason` 为原因代码）。
 * - `resumeTranscriptCopied`：Claude 恢复目标的 transcript 在别的配置目录（换过启动器），后端已复制到这次启动会读的目录，resume 能接上原对话。只做提示。
 * - `skillsNotMounted`：CLI 没有按会话的技能参数（Grok 1.0.x 顶层不再认 `--plugin-dir`），只能
 *   把技能链接进启动目录，而这次写不了（启动目录未登记等），本次会话没挂 CC-Panes 技能。
 * - `launchOptionAdjusted`：请求的模型 / 推理强度没有原样生效（降档、与模型冲突、模型没有档位、
 *   认不出模型），`message` 说明实际用了什么；同一句也在 dispatch_task 回执的 `launchWarnings` 里。
 */
export interface LaunchWarningPayload {
  kind: string;
  cliTool?: string;
  runtimeKind?: string;
  requestedProfileName?: string;
  cliMismatch?: boolean;
  runtimeMismatch?: boolean;
  usedProfileName?: string | null;
  bindMode?: string;
  sessionId?: string;
  resumeId?: string;
  exitCode?: number;
  matchedPattern?: string;
  launchId?: string | null;
  missingCli?: string;
  wslDistro?: string | null;
  reason?: string;
  issuedResumeId?: string | null;
  fixHint?: string;
  message?: string;
}

/**
 * 监听启动非致命警告并以 toast 提示用户。挂在 App 顶层一次即可。
 */
export function useLaunchWarnings(): void {
  const { t } = useTranslation(["panes", "common"]);

  useEffect(() => {
    let unlisten: (() => void) | undefined;
    let cancelled = false;

    void (async () => {
      try {
        const fn = await listenWebviewIfTauri<LaunchWarningPayload>(
          "terminal-launch-warning",
          (event) => {
            const payload = event.payload;
            if (!payload) return;
            if (payload.kind === "profileMismatch") {
              toastWarn(
                t("launchProfileMismatch", {
                  ns: "panes",
                  profile: payload.requestedProfileName ?? "",
                  cli: payload.cliTool ?? "",
                  used: payload.usedProfileName ?? t("common:default", { defaultValue: "default" }),
                }),
              );
            } else if (payload.kind === "orchestratorLoopbackWsl") {
              toastWarn(
                t("orchestratorLoopbackWsl", {
                  ns: "panes",
                  defaultValue:
                    "MCP 编排服务仅监听本机回环，且未检测到 WSL mirrored 网络，WSL 内 CLI 可能无法回连 ccpanes MCP。可在设置 → Web 访问中调整监听模式后重启应用。",
                }),
              );
            } else if (payload.kind === "codexResumeTargetMissing") {
              toastWarn(
                t("codexResumeTargetMissing", {
                  ns: "panes",
                  defaultValue: "未找到 Codex 恢复目标，已改为启动新会话。",
                }),
              );
            } else if (payload.kind === "codexResumeCaptureExhausted") {
              toastWarn(
                t("codexResumeCaptureExhausted", {
                  ns: "panes",
                  defaultValue:
                    "Codex 会话 id 捕获失败：本次会话的新 resume id 未能记录，下次恢复可能回到更早的对话。",
                }),
              );
            } else if (payload.kind === "resumeLaunchFailed") {
              if (
                payload.sessionId
                && payload.resumeId
                && isResumeTargetMissing(payload.matchedPattern)
              ) {
                // 撤掉死 id 并原位自动新建（防循环见 deadResumeRecovery）。
                const outcome = recoverFromDeadResume(payload.sessionId, payload.resumeId);
                if (outcome !== "stopped") {
                  toastWarn(
                    t(outcome === "relaunched" ? "resumeTargetMissingRelaunched" : "resumeTargetMissing", {
                      ns: "panes",
                      cli: payload.cliTool ?? "",
                    }),
                  );
                }
                return;
              }
              toastErr(
                t("resumeLaunchFailed", {
                  ns: "panes",
                  defaultValue:
                    "会话恢复失败：resume 目标可能已失效（{{cli}}）。原对话未能接上，可在该标签重新启动或新建会话。",
                  cli: payload.cliTool ?? "",
                }),
              );
            } else if (payload.kind === "resumeTranscriptCopied") {
              toastInfo(
                t("resumeTranscriptCopied", {
                  ns: "panes",
                  cli: payload.cliTool ?? "",
                }),
              );
            } else if (payload.kind === "mcpNotInjected") {
              toastWarn(
                t("mcpNotInjected", {
                  ns: "panes",
                  cli: payload.cliTool ?? "",
                  defaultValue: "MCP was not injected this time: the launch directory is not a project or workspace root ({{cli}}).",
                }),
              );
            } else if (payload.kind === "skillsNotMounted") {
              toastWarn(
                t("skillsNotMounted", {
                  ns: "panes",
                  cli: payload.cliTool ?? "",
                  defaultValue: "This Grok version can't mount skills per session: CC-Panes skills were not mounted this time ({{cli}}). Launch from a project or workspace root.",
                }),
              );
            } else if (payload.kind === "launchOptionAdjusted") {
              toastWarn(
                t("launchOptionAdjusted", {
                  ns: "panes",
                  cli: payload.cliTool ?? "",
                  message: payload.message ?? "",
                  defaultValue: "Launch option not applied as requested ({{cli}}): {{message}}",
                }),
              );
            } else if (payload.kind === "nativeCliMissing") {
              const missingCli = payload.missingCli ?? payload.cliTool ?? "";
              if (payload.sessionId) {
                usePanesStore.getState().markTerminalLaunchFailed(payload.sessionId, {
                  reason: payload.reason ?? "native-cli-missing",
                  at: Date.now(),
                  missingCli,
                  fixHint: payload.fixHint,
                  wslDistro: payload.wslDistro ?? undefined,
                });
              }
              toastErr(
                t("nativeCliMissing", {
                  ns: "panes",
                  cli: missingCli,
                  distro: payload.wslDistro ?? "",
                  fix: payload.fixHint ?? "",
                }),
              );
            }
          },
        );
        if (cancelled) fn();
        else unlisten = fn;
      } catch {
        // Web 运行时或监听失败：静默忽略（非致命提示，不应影响主流程）。
      }
    })();

    return () => {
      cancelled = true;
      unlisten?.();
    };
  }, [t]);
}

export default useLaunchWarnings;
