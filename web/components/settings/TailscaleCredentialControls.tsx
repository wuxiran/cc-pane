// 设置 → 设备与访问 → Tailscale → 凭证管理：让用户自己选 CC-Panes 管到哪一层
// （不管理 / 只引导登录 / auth key / API 令牌）。层级随设置一起保存，按**已保存**的层级生效；
// 密钥只进系统钥匙串，输入后不再回显。
import { useCallback, useEffect, useState } from "react";
import { useTranslation } from "react-i18next";
import { Loader2 } from "lucide-react";
import { toastErr, toastOk } from "@/lib/feedback";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { SegmentedTabs } from "@/components/ui/segmented";
import {
  clearTailscaleCredential,
  getTailscaleCredentialStatus,
  loginTailscale,
  saveTailscaleCredential,
  type TailscaleCredentialKind,
  type TailscaleCredentialStatus,
  type TailscaleServeError,
} from "@/services/accessService";
import { terminalPathLinkService } from "@/services/terminalPathLinkService";
import type { TailscaleCredentialMode, TailscaleStatus } from "@/types";
import { SettingsHint } from "./layout";
import TailnetOverviewPanel from "./TailnetOverviewPanel";
import { useCredentialErrorText } from "./TailscaleServeControls";

const LINE_CLASS = "m-0 text-[length:var(--text-small)] leading-5";
const MODES: TailscaleCredentialMode[] = ["none", "guided", "authKey", "api"];
const ERROR_TOAST_ID = "tailscale-credential-error";

interface TailscaleCredentialControlsProps {
  /** 设置草稿里的层级（用户刚选的） */
  mode: TailscaleCredentialMode;
  /** 已保存的层级：后端只认这个 */
  savedMode: TailscaleCredentialMode;
  onModeChange: (mode: TailscaleCredentialMode) => void;
  tailscale: TailscaleStatus | null;
  /** 登录成功后让上层重新检测 Tailscale 状态 */
  onConnected: () => void;
}

export default function TailscaleCredentialControls({
  mode,
  savedMode,
  onModeChange,
  tailscale,
  onConnected,
}: TailscaleCredentialControlsProps) {
  const { t } = useTranslation("settings");
  const errorText = useCredentialErrorText();
  const [status, setStatus] = useState<TailscaleCredentialStatus | null>(null);
  const [secret, setSecret] = useState("");
  const [busy, setBusy] = useState<"save" | "clear" | "login" | null>(null);
  const [authUrl, setAuthUrl] = useState<string | null>(null);

  useEffect(() => {
    // 读不到（非桌面端 / 命令失败）就当「状态未知」：不显示输入框，也不报错
    Promise.resolve()
      .then(getTailscaleCredentialStatus)
      .then((next) => setStatus(next ?? null))
      .catch(() => {});
  }, []);
  // 换层级后清掉没提交的输入，免得把上一栏的密钥带到下一栏
  useEffect(() => {
    setSecret("");
    setAuthUrl(null);
  }, [mode]);

  const fail = useCallback(
    (error: TailscaleServeError | string) =>
      toastErr(typeof error === "string" ? error : errorText(error), { id: ERROR_TOAST_ID }),
    [errorText],
  );

  const kind: TailscaleCredentialKind | null = mode === "authKey" ? "authKey" : mode === "api" ? "apiToken" : null;
  const active = mode === savedMode;
  const saved = (which: TailscaleCredentialKind) =>
    Boolean(which === "authKey" ? status?.authKeySaved : status?.apiTokenSaved);

  async function mutate(action: "save" | "clear", which: TailscaleCredentialKind) {
    setBusy(action);
    try {
      const outcome = await (action === "save" ? saveTailscaleCredential(which, secret) : clearTailscaleCredential(which));
      if (outcome.error) return void fail(outcome.error);
      if (outcome.value) setStatus(outcome.value);
      if (action === "save") setSecret("");
      toastOk(t(`webAccessSection.tailscale.credentials.${action === "save" ? "savedOk" : "cleared"}`));
    } catch (reason) {
      fail(String(reason));
    } finally {
      setBusy(null);
    }
  }

  async function login() {
    setBusy("login");
    try {
      const outcome = await loginTailscale();
      if (outcome.error) return void fail(outcome.error);
      setAuthUrl(outcome.value?.authUrl ?? null);
      if (outcome.value?.connected) {
        toastOk(t("webAccessSection.tailscale.credentials.connected"));
        onConnected();
      }
    } catch (reason) {
      fail(String(reason));
    } finally {
      setBusy(null);
    }
  }

  const needsLogin = Boolean(tailscale?.installed) && tailscale?.backendState !== "Running";
  const canLogin = active && savedMode !== "none" && needsLogin && (kind === null || saved(kind));
  const leftovers = (["authKey", "apiToken"] as const).filter((which) => which !== kind && saved(which));

  return (
    <div className="flex flex-col gap-2" data-testid="tailscale-credentials">
      <div className="flex flex-wrap items-center justify-between gap-2">
        <p className={LINE_CLASS} style={{ color: "var(--app-text-primary)" }}>
          {t("webAccessSection.tailscale.credentials.title")}
        </p>
        <SegmentedTabs
          size="sm"
          aria-label={t("webAccessSection.tailscale.credentials.title")}
          value={mode}
          onValueChange={onModeChange}
          items={MODES.map((value) => ({ value, label: t(`webAccessSection.tailscale.credentials.modes.${value}`) }))}
        />
      </div>
      <SettingsHint>{t(`webAccessSection.tailscale.credentials.modeHints.${mode}`)}</SettingsHint>
      {!active ? (
        <SettingsHint className="text-[var(--app-status-warning)]">
          {t("webAccessSection.tailscale.credentials.saveFirst")}
        </SettingsHint>
      ) : null}

      {kind && active && status && !status.keychainAvailable ? (
        <p className={LINE_CLASS} style={{ color: "var(--app-status-danger)" }} data-testid="tailscale-keychain-unavailable">
          {t("webAccessSection.tailscale.credentials.keychainUnavailable")}
        </p>
      ) : null}
      {kind && active && status?.keychainAvailable ? (
        <div className="flex flex-wrap items-center gap-2">
          <Input
            type="password"
            autoComplete="off"
            aria-label={t(`webAccessSection.tailscale.credentials.${kind}Label`)}
            className="h-8 min-w-0 flex-1 bg-[var(--app-content)] text-[length:var(--text-row)]"
            value={secret}
            onChange={(event) => setSecret(event.target.value)}
            placeholder={
              saved(kind)
                ? t("webAccessSection.tailscale.credentials.saved")
                : t(`webAccessSection.tailscale.credentials.${kind}Placeholder`)
            }
            data-testid="tailscale-credential-input"
          />
          <Button
            type="button"
            size="sm"
            disabled={busy !== null || secret.trim() === ""}
            onClick={() => void mutate("save", kind)}
            data-testid="tailscale-credential-save"
          >
            {t("webAccessSection.tailscale.credentials.save")}
          </Button>
          {saved(kind) ? (
            <Button
              type="button"
              size="sm"
              variant="secondary"
              disabled={busy !== null}
              onClick={() => void mutate("clear", kind)}
              data-testid="tailscale-credential-clear"
            >
              {t("webAccessSection.tailscale.credentials.clear")}
            </Button>
          ) : null}
        </div>
      ) : null}

      {leftovers.map((which) => (
        <div key={which} className="flex flex-wrap items-center justify-between gap-2" data-testid={`tailscale-leftover-${which}`}>
          <p className={LINE_CLASS} style={{ color: "var(--app-text-secondary)" }}>
            {t(`webAccessSection.tailscale.credentials.${which === "authKey" ? "leftoverAuthKey" : "leftoverApiToken"}`)}
          </p>
          <Button type="button" size="sm" variant="secondary" disabled={busy !== null} onClick={() => void mutate("clear", which)}>
            {t("webAccessSection.tailscale.credentials.clear")}
          </Button>
        </div>
      ))}

      {canLogin ? (
        <div>
          <Button type="button" size="sm" variant="secondary" disabled={busy !== null} onClick={() => void login()} data-testid="tailscale-login">
            {busy === "login" ? <Loader2 className="mr-1 h-3.5 w-3.5 animate-spin" /> : null}
            {t(`webAccessSection.tailscale.credentials.${savedMode === "guided" ? "login" : "connect"}`)}
          </Button>
        </div>
      ) : null}
      {authUrl ? (
        <div className="flex flex-col gap-1" data-testid="tailscale-auth-url">
          <p className={LINE_CLASS} style={{ color: "var(--app-text-secondary)" }}>
            {t("webAccessSection.tailscale.credentials.openAuthUrl")}
          </p>
          <div className="flex flex-wrap items-center gap-2">
            <code className="min-w-0 flex-1 break-all text-[length:var(--text-small)] text-[var(--app-text-primary)]">{authUrl}</code>
            <Button
              type="button"
              size="sm"
              variant="secondary"
              onClick={() => void terminalPathLinkService.openExternalUrl(authUrl).catch((reason) => fail(String(reason)))}
            >
              {t("webAccessSection.tailscale.credentials.open")}
            </Button>
          </div>
        </div>
      ) : null}

      {active && savedMode === "api" && saved("apiToken") ? <TailnetOverviewPanel /> : null}
    </div>
  );
}
