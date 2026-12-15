import { createRoot } from "react-dom/client";
import { invoke } from "@tauri-apps/api/core";
import i18n from "i18next";
import { initReactI18next } from "react-i18next";
import settings from "@/i18n/locales/en/settings.json";
import WebAccessOrchestratorBlock from "@/components/settings/WebAccessOrchestratorBlock";
import { mcpService } from "@/services/mcpService";

async function check() {
  await i18n.use(initReactI18next).init({
    lng: "en", resources: { en: { settings } }, interpolation: { escapeValue: false },
  });
  const mount = document.getElementById("root")!;
  createRoot(mount).render(
    <WebAccessOrchestratorBlock
      orchestrator={{host:"auto", bindMode:"loopback"}}
      onOrchestratorChange={() => { throw Error("read-only fixture"); }}
    />
  );
  const status = await mcpService.getOrchestratorStatus();
  if (!status || status.host !== "daemon" || status.lifecycle !== "ready") {
    throw Error("The isolated host did not answer the production desktop status command");
  }
  for (let index = 0; index < 65; index++) {
    await new Promise(resolve => setTimeout(resolve, 180));
    const host = document.getElementById("orchestrator-host-mode");
    const rendered = !!host && host.getBoundingClientRect().height > 0
      && mount.textContent?.includes("Automatic (preview)")
      && mount.textContent?.includes("Local daemon · Port " + status.port)
      && mount.textContent?.includes("Runtime status: Ready");
    if (rendered && await invoke("gui_receipt", { status, rendered: true, error: null })) return;
  }
  throw Error("Missing render or control connection: " + mount.textContent?.slice(-240));
}

void check().catch((error) => invoke("gui_receipt", {
  status: {}, rendered: false, error: String(error),
}));
