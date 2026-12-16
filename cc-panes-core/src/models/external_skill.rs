use serde::{Deserialize, Serialize};
use std::path::PathBuf;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct DiscoveredExternalSkill {
    pub id: String,
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    pub source: ExternalSkillSource,
    pub path: PathBuf,
    pub content_sha256: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub installed_at: Option<String>,
}

/// 技能来自哪里。序列化形态 `{"kind":"claude"}` / `{"kind":"plugin","pluginId":"…"}`；
/// `kind` 除了 `plugin` 就是 CLI id，由各 adapter 声明（docs/124 discovery），这里不枚举。
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Hash)]
#[serde(try_from = "SourceWire", into = "SourceWire")]
pub enum ExternalSkillSource {
    /// 某个 CLI 的用户级技能目录
    Cli(String),
    Plugin {
        plugin_id: String,
    },
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct SourceWire {
    kind: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    plugin_id: Option<String>,
}

impl From<ExternalSkillSource> for SourceWire {
    fn from(source: ExternalSkillSource) -> Self {
        Self {
            kind: source.kind().to_string(),
            plugin_id: match source {
                ExternalSkillSource::Plugin { plugin_id } => Some(plugin_id),
                ExternalSkillSource::Cli(_) => None,
            },
        }
    }
}

impl TryFrom<SourceWire> for ExternalSkillSource {
    type Error = String;

    fn try_from(wire: SourceWire) -> Result<Self, Self::Error> {
        if wire.kind != Self::PLUGIN_KIND {
            return Ok(Self::Cli(wire.kind));
        }
        let plugin_id = wire
            .plugin_id
            .ok_or("plugin skill source requires pluginId")?;
        Ok(Self::Plugin { plugin_id })
    }
}

impl ExternalSkillSource {
    /// Claude Code 插件自带技能的来源名，不是 CLI。
    pub const PLUGIN_KIND: &'static str = "plugin";

    /// 来源名：CLI id 或 `plugin`。过滤参数、序列化的 `kind` 都用它。
    pub fn kind(&self) -> &str {
        match self {
            Self::Cli(id) => id,
            Self::Plugin { .. } => Self::PLUGIN_KIND,
        }
    }

    pub fn id_prefix(&self) -> String {
        match self {
            Self::Cli(id) => id.clone(),
            Self::Plugin { plugin_id } => format!("plugin:{}", plugin_id),
        }
    }

    pub fn resolved_source(&self) -> String {
        format!("external_{}", self.kind())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 已有的 API 取值不能变。
    #[test]
    fn wire_format_is_unchanged_for_existing_sources() {
        let plugin = ExternalSkillSource::Plugin {
            plugin_id: "ccpanes".to_string(),
        };
        for (source, json, resolved) in [
            (
                ExternalSkillSource::Cli("claude".to_string()),
                r#"{"kind":"claude"}"#,
                "external_claude",
            ),
            (
                ExternalSkillSource::Cli("codex".to_string()),
                r#"{"kind":"codex"}"#,
                "external_codex",
            ),
            (
                plugin,
                r#"{"kind":"plugin","pluginId":"ccpanes"}"#,
                "external_plugin",
            ),
        ] {
            assert_eq!(serde_json::to_string(&source).unwrap(), json);
            assert_eq!(
                serde_json::from_str::<ExternalSkillSource>(json).unwrap(),
                source
            );
            assert_eq!(source.resolved_source(), resolved);
        }
        assert!(serde_json::from_str::<ExternalSkillSource>(r#"{"kind":"plugin"}"#).is_err());
    }
}
