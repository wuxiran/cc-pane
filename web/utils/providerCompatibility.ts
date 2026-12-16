import { cliDescriptorFor } from "@/lib/cliDescriptors";
import type { CliToolInfo, KnownCliTool } from "@/types/terminal";
import type { ProviderType } from "@/types/provider";

/**
 * Stable fallback used while the adapter capability list is loading.
 *
 * The capability response is asynchronous, so treating a missing entry as
 * compatible with every CLI makes the Provider list/counts jump between tabs
 * on the first render. Until then, use the same list the adapters declare
 * (bundled in cliDescriptors.json); once an adapter reports capabilities,
 * that response remains authoritative.
 */
function fallbackCompatibleProviderTypes(cliTool: string): readonly ProviderType[] | null {
  if (cliTool === "none") return [];
  return cliDescriptorFor(cliTool)?.compatibleProviderTypes ?? null;
}

export function compatibleProviderTypesForCli(
  cliTool: string,
  tools: CliToolInfo[],
): string[] | null {
  if (cliTool === "none") return [];
  return tools.find((tool) => tool.id === cliTool)?.capabilities?.compatibleProviderTypes ?? null;
}

export function isProviderTypeCompatibleWithCli(
  providerType: ProviderType,
  cliTool: string,
  tools: CliToolInfo[],
): boolean {
  const compatibleTypes = compatibleProviderTypesForCli(cliTool, tools);
  if (compatibleTypes !== null) return compatibleTypes.includes(providerType);

  // Capability discovery is asynchronous. Use the stable built-in mapping
  // until it returns so the first render matches the eventual tab contents.
  const fallbackTypes = fallbackCompatibleProviderTypes(cliTool);
  return fallbackTypes === null || fallbackTypes.includes(providerType);
}

export function compatibleCliToolsForProviderType(
  providerType: ProviderType,
  tools: CliToolInfo[],
  candidates: readonly KnownCliTool[],
): KnownCliTool[] {
  return candidates.filter((cliTool) =>
    isProviderTypeCompatibleWithCli(providerType, cliTool, tools));
}
