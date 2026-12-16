use crate::models::{DiscoveredExternalSkill, ExternalSkillSource};
use crate::utils::{AppError, AppResult};
use cc_cli_adapters::CliToolRegistry;
use chrono::{DateTime, Utc};
use sha2::{Digest, Sha256};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use tracing::warn;

const SKILL_FILE_NAME: &str = "SKILL.md";

pub struct ExternalSkillRegistry {
    cli_registry: Arc<CliToolRegistry>,
    plugins_root: PathBuf,
    skill_roots_override: Option<Vec<(String, PathBuf)>>,
}

impl ExternalSkillRegistry {
    pub fn new(cli_registry: Arc<CliToolRegistry>) -> Self {
        Self {
            cli_registry,
            plugins_root: default_plugins_root(),
            skill_roots_override: None,
        }
    }

    pub fn with_plugins_root(cli_registry: Arc<CliToolRegistry>, plugins_root: PathBuf) -> Self {
        Self {
            cli_registry,
            plugins_root,
            skill_roots_override: None,
        }
    }

    #[cfg(test)]
    pub(crate) fn with_roots_for_test(
        skill_roots: Vec<(String, PathBuf)>,
        plugins_root: PathBuf,
    ) -> Self {
        Self {
            cli_registry: Arc::new(CliToolRegistry::new()),
            plugins_root,
            skill_roots_override: Some(skill_roots),
        }
    }

    pub fn list(&self) -> AppResult<Vec<DiscoveredExternalSkill>> {
        let mut skills = Vec::new();
        for (tool_id, root) in self.skill_roots() {
            // 一个 CLI 的目录读不了不影响其他来源
            if let Err(error) = self.scan_skill_dir(
                &mut skills,
                &root,
                ExternalSkillSource::Cli(tool_id.clone()),
            ) {
                warn!(cli = %tool_id, root = %root.display(), %error, "external skills: cannot scan this CLI's skills directory, skipped");
            }
        }
        self.scan_plugin_skills(&mut skills)?;
        skills.sort_by(|left, right| left.id.cmp(&right.id));
        Ok(skills)
    }

    /// 能用来过滤的来源名：声明了用户级技能目录的 CLI，加上 `plugin`。
    pub fn source_kinds(&self) -> Vec<String> {
        self.skill_roots()
            .into_iter()
            .map(|(tool_id, _)| tool_id)
            .chain([ExternalSkillSource::PLUGIN_KIND.to_string()])
            .collect()
    }

    /// 按来源名过滤（不分大小写）；`None` 或空白 = 全部，不认识的来源报错。
    /// Tauri 命令、HTTP 路由和 MCP 工具共用这一个判断。
    pub fn list_filtered(&self, source: Option<&str>) -> AppResult<Vec<DiscoveredExternalSkill>> {
        let Some(source) = source.map(str::trim).filter(|value| !value.is_empty()) else {
            return self.list();
        };
        let source = source.to_ascii_lowercase();
        let kinds = self.source_kinds();
        if !kinds.contains(&source) {
            return Err(AppError::from(format!(
                "Unsupported external skill source '{}'; expected one of: {}",
                source,
                kinds.join(", ")
            )));
        }
        let mut skills = self.list()?;
        skills.retain(|skill| skill.source.kind() == source);
        Ok(skills)
    }

    pub fn get(&self, id: &str) -> AppResult<Option<DiscoveredExternalSkill>> {
        Ok(self.list()?.into_iter().find(|skill| skill.id == id))
    }

    fn skill_roots(&self) -> Vec<(String, PathBuf)> {
        self.skill_roots_override
            .clone()
            .unwrap_or_else(|| self.cli_registry.user_skills_dirs())
    }

    fn scan_plugin_skills(&self, skills: &mut Vec<DiscoveredExternalSkill>) -> AppResult<()> {
        if !self.plugins_root.is_dir() {
            return Ok(());
        }

        for entry in fs::read_dir(&self.plugins_root)? {
            let entry = entry?;
            if !entry.file_type()?.is_dir() {
                continue;
            }
            let Some(plugin_id) = entry.file_name().to_str().map(str::to_string) else {
                continue;
            };
            let skills_root = entry.path().join("skills");
            self.scan_skill_dir(
                skills,
                &skills_root,
                ExternalSkillSource::Plugin { plugin_id },
            )?;
        }
        Ok(())
    }

    fn scan_skill_dir(
        &self,
        skills: &mut Vec<DiscoveredExternalSkill>,
        root: &Path,
        source: ExternalSkillSource,
    ) -> AppResult<()> {
        if !root.is_dir() {
            return Ok(());
        }

        for entry in fs::read_dir(root)? {
            let entry = entry?;
            if !entry.file_type()?.is_dir() {
                continue;
            }
            let Some(dir_name) = entry.file_name().to_str().map(str::to_string) else {
                continue;
            };
            let skill_path = entry.path().join(SKILL_FILE_NAME);
            if !skill_path.is_file() {
                continue;
            }
            skills.push(Self::read_skill(&skill_path, &dir_name, &source)?);
        }
        Ok(())
    }

    fn read_skill(
        path: &Path,
        dir_name: &str,
        source: &ExternalSkillSource,
    ) -> AppResult<DiscoveredExternalSkill> {
        let content = fs::read_to_string(path)?;
        let (name, description) = parse_skill_metadata(&content, dir_name);
        Ok(DiscoveredExternalSkill {
            id: format!("{}:{}", source.id_prefix(), dir_name),
            name,
            description,
            source: source.clone(),
            path: path.to_path_buf(),
            content_sha256: sha256_hex(&content),
            installed_at: modified_at(path),
        })
    }
}

fn default_plugins_root() -> PathBuf {
    dirs::home_dir()
        .unwrap_or_else(|| PathBuf::from("."))
        .join(".claude")
        .join("plugins")
}

/// Parse `name` / `description` from a SKILL.md (frontmatter first, body
/// first line as fallback). Shared by external discovery and the skill market's
/// repository installer, so both see the same metadata for the same file.
pub fn parse_skill_metadata(content: &str, fallback_name: &str) -> (String, Option<String>) {
    let normalized = content.trim_start_matches('\u{feff}');
    if let Some((frontmatter, body)) = split_frontmatter(normalized) {
        let name = frontmatter_scalar(frontmatter, "name");
        let description = frontmatter_scalar(frontmatter, "description");
        let description = description.or_else(|| first_content_line(body));
        return (
            name.unwrap_or_else(|| fallback_name.to_string()),
            description,
        );
    }

    (fallback_name.to_string(), first_content_line(normalized))
}

/// Read a single top-level frontmatter field from a full SKILL.md document.
pub fn skill_frontmatter_field(content: &str, key: &str) -> Option<String> {
    let normalized = content.trim_start_matches('\u{feff}');
    let (frontmatter, _) = split_frontmatter(normalized)?;
    frontmatter_scalar(frontmatter, key)
}

/// Read a top-level scalar from YAML-ish frontmatter. Supports inline values
/// and block scalars (`key: >` / `key: |` followed by indented lines), which is
/// how many published skills write multi-sentence descriptions.
fn frontmatter_scalar(frontmatter: &str, key: &str) -> Option<String> {
    let mut lines = frontmatter.lines().peekable();
    while let Some(line) = lines.next() {
        if line.starts_with([' ', '\t']) {
            continue;
        }
        let Some((line_key, raw_value)) = line.split_once(':') else {
            continue;
        };
        if line_key.trim() != key {
            continue;
        }
        let inline = raw_value.trim();
        let is_block = inline.is_empty() || matches!(inline, ">" | "|" | ">-" | "|-" | ">+" | "|+");
        if !is_block {
            let value = clean_frontmatter_value(inline);
            return (!value.is_empty()).then_some(value);
        }
        let mut parts = Vec::new();
        while let Some(next) = lines.peek() {
            if next.trim().is_empty() {
                lines.next();
                continue;
            }
            if !next.starts_with([' ', '\t']) {
                break;
            }
            parts.push(next.trim().to_string());
            lines.next();
        }
        let joined = parts.join(" ");
        let value = clean_frontmatter_value(&joined);
        return (!value.is_empty()).then_some(value);
    }
    None
}

fn split_frontmatter(content: &str) -> Option<(&str, &str)> {
    // 用 split_inclusive('\n') 保留换行符，按真实字节长度累加游标，
    // 避免手动假设行终止符长度（CRLF 是 2 字节，LF 是 1 字节）。旧实现按
    // `line_len + 1` 累加，遇到 CRLF 文件时游标逐行偏移，最终可能落在多字节
    // UTF-8 字符内部导致 slice panic（见 issue #34）。所有边界都取自累加的
    // 字节长度或 '\n'（ASCII）分割点，始终落在合法 char 边界上。
    let mut cursor: usize = 0;
    let mut frontmatter_start: Option<usize> = None;

    for line in content.split_inclusive('\n') {
        let line_start = cursor;
        cursor += line.len();
        let trimmed = line.trim_end_matches(['\n', '\r']).trim();

        match frontmatter_start {
            // 第一行必须是起始分隔符 `---`
            None => {
                if trimmed != "---" {
                    return None;
                }
                frontmatter_start = Some(cursor);
            }
            // 遇到结束分隔符 `---`：frontmatter 为两分隔符之间的内容，body 为其后全部
            Some(start) => {
                if trimmed == "---" {
                    return Some((&content[start..line_start], &content[cursor..]));
                }
            }
        }
    }
    None
}

fn clean_frontmatter_value(value: &str) -> String {
    value
        .trim()
        .trim_matches('"')
        .trim_matches('\'')
        .trim()
        .to_string()
}

fn first_content_line(content: &str) -> Option<String> {
    content
        .lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .map(|line| line.trim_start_matches('#').trim().to_string())
        .filter(|line| !line.is_empty())
}

fn sha256_hex(content: &str) -> String {
    let digest = Sha256::digest(content.as_bytes());
    digest
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect::<String>()
}

fn modified_at(path: &Path) -> Option<String> {
    let modified = fs::metadata(path).ok()?.modified().ok()?;
    let datetime = DateTime::<Utc>::from(modified);
    Some(datetime.to_rfc3339())
}

#[cfg(test)]
#[path = "external_skill_registry_tests.rs"]
mod tests;
