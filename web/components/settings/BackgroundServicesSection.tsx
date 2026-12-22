// 设置 → 后台服务：后台能力、后台服务自启与远程审批、编排器（MCP 端点）、在其他应用中使用（MCP）。
// 从「设备与访问」（WebAccessSection）拆出；各段的搜索锚点 id（web-access-*）保持不变，旧深链照常定位。
import BackgroundCapabilitiesBlock from "./BackgroundCapabilitiesBlock";
import CcpanesMcpCard from "./CcpanesMcpCard";
import WebAccessOrchestratorBlock from "./WebAccessOrchestratorBlock";
import { isTauriRuntime } from "@/services/runtime";
import type { OrchestratorSettings } from "@/types";

interface BackgroundServicesSectionProps {
  value: OrchestratorSettings;
  onChange: (value: OrchestratorSettings) => void;
}

export default function BackgroundServicesSection({ value, onChange }: BackgroundServicesSectionProps) {
  const desktop = isTauriRuntime();
  return (
    <>
      {desktop && <BackgroundCapabilitiesBlock orchestrator={value} onChange={onChange} />}
      <WebAccessOrchestratorBlock orchestrator={value} onOrchestratorChange={onChange} />
      {desktop && <CcpanesMcpCard variant="section" />}
    </>
  );
}
