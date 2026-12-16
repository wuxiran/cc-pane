import { CLI_DESCRIPTORS } from "@/lib/cliDescriptors";

/** 「未安装」报错里带的可能是 CLI id，也可能是可执行名（kiro-cli / agy），两者都认。 */
export function getCliInstallHint(toolName: string): string | null {
  const key = toolName.trim().toLowerCase();
  const match = Object.entries(CLI_DESCRIPTORS).find(
    ([id, descriptor]) => id === key || descriptor.executable === key,
  );
  return match?.[1].install.missingHint ?? null;
}
