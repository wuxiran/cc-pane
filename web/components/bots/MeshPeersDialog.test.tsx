import { beforeEach, describe, expect, it, vi } from "vitest";
import { fireEvent, render, screen, waitFor } from "@testing-library/react";
import type { DiscoveryReport, MeshPeer } from "@/types/botMesh";

const peers = vi.fn();
const discover = vi.fn();
const confirmPeerAddress = vi.fn();

vi.mock("react-i18next", () => ({
  useTranslation: () => ({ t: (key: string, params?: Record<string, string>) => (params?.name ? `${key}:${params.name}` : key) }),
  initReactI18next: { type: "3rdParty", init: () => {} },
}));
vi.mock("@/services/botMeshService", () => ({
  botMeshService: {
    peers: () => peers(),
    discover: () => discover(),
    confirmPeerAddress: (...args: unknown[]) => confirmPeerAddress(...args),
    pair: vi.fn(),
    removePeer: vi.fn(),
  },
}));
vi.mock("@/services/nativeDialog", () => ({ nativeConfirm: vi.fn() }));
vi.mock("@/lib/feedback", () => ({ toastOk: vi.fn(), toastErr: vi.fn() }));

import MeshPeersDialog from "./MeshPeersDialog";

const studio: MeshPeer = {
  deviceId: "dev-1",
  name: "Studio",
  kind: "direct",
  targetLabel: "http://10.0.0.2:18080",
  hasToken: true,
  addresses: [{ url: "http://10.0.0.2:18080", source: "manual" }],
};

const report: DiscoveryReport = {
  nodes: [
    {
      source: "lan",
      name: "Studio",
      instanceId: "inst-b",
      addresses: ["http://192.168.1.9:18080"],
      online: true,
      reachable: true,
      candidateDeviceId: "dev-1",
    },
    { source: "lan", name: "Stranger", addresses: ["http://192.168.1.7:18080"], online: true, reachable: true },
  ],
  tailscale: "running",
  mdns: "ok",
  advertising: true,
};

describe("MeshPeersDialog", () => {
  beforeEach(() => {
    peers.mockReset().mockResolvedValue([studio]);
    discover.mockReset().mockResolvedValue(report);
    confirmPeerAddress.mockReset().mockResolvedValue(undefined);
  });

  it("lists instance-id matches as candidates that need an explicit confirm", async () => {
    render(<MeshPeersDialog open onClose={() => {}} onChanged={() => {}} />);
    const candidate = await screen.findByTestId("mesh-candidate");
    expect(candidate).toHaveTextContent("bots.mesh.candidateTitle:Studio");
    expect(confirmPeerAddress).not.toHaveBeenCalled();
    // 非候选的陌生节点仍在「可配对」列表里，候选不重复出现。
    expect(screen.getByText("Stranger")).toBeInTheDocument();
    fireEvent.click(screen.getByText("bots.mesh.candidateConfirm"));
    await waitFor(() =>
      expect(confirmPeerAddress).toHaveBeenCalledWith("dev-1", "http://192.168.1.9:18080", "lan"),
    );
  });
});
