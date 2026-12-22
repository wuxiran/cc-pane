// 额外账号目录：默认位置之外，CLI 还有哪些配置目录。数据按 CLI id 存，目前只有 Claude Code 会用到。
// 草稿改动会自动保存，所以只有写法合法的路径才写进草稿。
import { useEffect, useState } from "react";
import { Plus, Trash2 } from "lucide-react";
import { useTranslation } from "react-i18next";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import type { AccountDirSettings, CliAccountDirs } from "@/types";
import { accountDirError, accountPointerError, type AccountPathError } from "./accountDirRules";
import { SettingsRow, SettingsSection } from "./layout";
import { SettingsMoreInfo } from "./SettingsMoreInfo";

const CLI_ID = "claude";
const EMPTY: CliAccountDirs = { dirs: [], currentAccountFile: null };

interface AccountDirsSectionProps {
  value: AccountDirSettings;
  onChange: (value: AccountDirSettings) => void;
}

export default function AccountDirsSection({ value, onChange }: AccountDirsSectionProps) {
  const { t } = useTranslation("settings");
  const config = value.clis[CLI_ID] ?? EMPTY;
  const savedPointer = config.currentAccountFile ?? "";
  const [newDir, setNewDir] = useState("");
  const [dirError, setDirError] = useState<AccountPathError | null>(null);
  const [pointer, setPointer] = useState(savedPointer);
  const [pointerError, setPointerError] = useState<AccountPathError | null>(null);

  useEffect(() => {
    setPointer(savedPointer);
    setPointerError(null);
  }, [savedPointer]);

  function update(next: Partial<CliAccountDirs>) {
    const merged = { ...config, ...next };
    const clis = { ...value.clis };
    if (merged.dirs.length || merged.currentAccountFile) clis[CLI_ID] = merged;
    else delete clis[CLI_ID];
    onChange({ ...value, clis });
  }

  function addDir() {
    const dir = newDir.trim();
    if (!dir) return;
    const error = accountDirError(dir);
    setDirError(error);
    if (error) return;
    if (!config.dirs.includes(dir)) update({ dirs: [...config.dirs, dir] });
    setNewDir("");
  }

  function commitPointer() {
    const file = pointer.trim();
    const error = file ? accountPointerError(file) : null;
    setPointerError(error);
    if (!error && file !== savedPointer) update({ currentAccountFile: file || null });
  }

  const errorText = (id: string, error: AccountPathError | null) => error && (
    <p id={id} role="alert" className="mt-1 text-[length:var(--text-caption)] text-[var(--app-status-danger)]">
      {t(`accountDirs.errors.${error}`)}
    </p>
  );

  return (
    <SettingsSection
      title={t("accountDirs.title")}
      description={<SettingsMoreInfo detail={t("accountDirs.descriptionDetail")}>{t("accountDirs.description")}</SettingsMoreInfo>}
      sectionId="cli-account-dirs"
      data-testid="account-dirs-editor"
    >
      {config.dirs.map((dir) => (
        <SettingsRow
          key={dir}
          title={<span className="break-all font-mono text-xs">{dir}</span>}
          control={(
            <Button
              type="button"
              size="icon-sm"
              variant="ghost"
              aria-label={t("accountDirs.remove", { dir })}
              onClick={() => update({ dirs: config.dirs.filter((item) => item !== dir) })}
            >
              <Trash2 size={14} />
            </Button>
          )}
        />
      ))}
      <SettingsRow
        title={t("accountDirs.dirs")}
        htmlFor="account-dirs-new"
        description={t("accountDirs.dirsDesc")}
        control={(
          <Button type="button" size="sm" variant="secondary" disabled={!newDir.trim()} onClick={addDir}>
            <Plus size={14} />
            {t("accountDirs.add")}
          </Button>
        )}
      >
        <Input
          id="account-dirs-new"
          value={newDir}
          onChange={(event) => { setNewDir(event.target.value); setDirError(null); }}
          onKeyDown={(event) => { if (event.key === "Enter" && !event.nativeEvent.isComposing) addDir(); }}
          placeholder="~/accounts/*/config"
          aria-invalid={dirError !== null}
          aria-describedby={dirError ? "account-dirs-new-error" : undefined}
          className="h-8 font-mono text-xs"
        />
        {errorText("account-dirs-new-error", dirError)}
      </SettingsRow>
      <SettingsRow
        title={t("accountDirs.pointer")}
        htmlFor="account-dirs-pointer"
        description={t("accountDirs.pointerDesc")}
      >
        <Input
          id="account-dirs-pointer"
          value={pointer}
          onChange={(event) => { setPointer(event.target.value); setPointerError(null); }}
          onBlur={commitPointer}
          onKeyDown={(event) => { if (event.key === "Enter" && !event.nativeEvent.isComposing) commitPointer(); }}
          placeholder="~/accounts/current"
          aria-invalid={pointerError !== null}
          aria-describedby={pointerError ? "account-dirs-pointer-error" : undefined}
          className="h-8 font-mono text-xs"
        />
        {errorText("account-dirs-pointer-error", pointerError)}
      </SettingsRow>
    </SettingsSection>
  );
}
