// 供应商表单里的「启动命令」：用这个供应商启动它的原生 CLI 时，换成另一个可执行程序
// （比如包了一层的账号切换器）。留空 = 沿用「设置 → CLI 启动命令」或默认命令。
import { useTranslation } from "react-i18next";
import { FormField } from "@/components/ui/form-field";
import { Input } from "@/components/ui/input";
import type { ProviderType } from "@/types/provider";
import { nativeCliForProviderType } from "./launchProfileImport";

interface ProviderLaunchCommandFieldProps {
  providerType: ProviderType;
  value: Record<string, string>;
  onChange: (value: Record<string, string>) => void;
}

export default function ProviderLaunchCommandField({ providerType, value, onChange }: ProviderLaunchCommandFieldProps) {
  const { t } = useTranslation("providers");
  const cli = nativeCliForProviderType(providerType);
  if (!cli) return null;
  const update = (command: string) => {
    const next = { ...value };
    if (command.trim()) next[cli] = command;
    else delete next[cli];
    onChange(next);
  };
  return (
    <FormField label={t("launchCommand.label", { cli })} className="flex flex-col gap-1.5" labelClassName="text-xs font-medium">
      {({ id }) => (
        <>
          <Input id={id} className="h-10 font-mono text-sm" value={value[cli] ?? ""} placeholder={cli}
            onChange={(event) => update(event.target.value)} data-testid="provider-launch-command" />
          <p className="m-0 text-xs text-[var(--app-text-tertiary)]">{t("launchCommand.hint", { cli })}</p>
        </>
      )}
    </FormField>
  );
}
