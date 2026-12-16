use super::skill_market_catalog::SkillMarketCatalog;
use super::skill_repo_fetcher::{RepoListing, RepoRef, SkillRepoFetcher};
use crate::utils::{AppError, AppResult};
use cc_panes_core::models::skill_library::SkillProvenance;
use cc_panes_core::services::skill_library_service::GithubDirInstall;
use cc_panes_core::services::{
    parse_skill_metadata, skill_frontmatter_field, InstalledUserSkill, SkillLibraryService,
    UserSkillService,
};
use futures_util::stream::{self, StreamExt};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;
use tracing::{debug, info, warn};

const DEFAULT_SKILL_MARKET_INDEX_URL: &str =
    "https://raw.githubusercontent.com/wuxiran/cc-panes/main/skill-market/index.json";

/// The curated index shipped with this build. Always merged underneath the remote index so a
/// fresh install (or an offline one) still has a populated market; the remote copy can add or
/// override entries without a release.
const EMBEDDED_SKILL_MARKET_INDEX: &str = include_str!("../../../skill-market/index.json");

/// Hard limits for repository installs; a skill is instructions plus a few helpers, not a
/// vendored application. Anything larger is almost certainly the wrong directory.
const MAX_REPO_SKILL_FILES: usize = 300;
const MAX_REPO_SKILL_TOTAL_BYTES: u64 = 30 * 1024 * 1024;
const MAX_REPO_SKILL_FILE_BYTES: u64 = 8 * 1024 * 1024;
const REPO_DOWNLOAD_CONCURRENCY: usize = 6;

pub const SKILL_SOURCE_CURATED: &str = "curated";
pub const SKILL_SOURCE_ANTHROPICS: &str = "anthropics";
pub const SKILL_SOURCE_SKILLS_SH: &str = "skills-sh";

fn default_source() -> String {
    SKILL_SOURCE_CURATED.to_string()
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct SkillMarketEntry {
    pub id: String,
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub category: Option<String>,
    #[serde(default)]
    pub tags: Vec<String>,
    pub version: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub license: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub homepage_url: Option<String>,
    /// Single-file skill: direct URL of the SKILL.md (requires `sha256`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub content_url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sha256: Option<String>,
    #[serde(default)]
    pub recommended: bool,
    /// Where the entry came from: `curated` (our index), `anthropics`, `skills-sh`.
    #[serde(default = "default_source")]
    pub source: String,
    /// Directory skill: GitHub `owner/repo` hosting the skill folder.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub repo: Option<String>,
    /// Directory skill: folder inside the repository (empty = repository root).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub git_ref: Option<String>,
    /// Shown in the market's featured strip.
    #[serde(default)]
    pub featured: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub installs: Option<u64>,
}

impl Default for SkillMarketEntry {
    fn default() -> Self {
        Self {
            id: String::new(),
            name: String::new(),
            description: None,
            category: None,
            tags: Vec::new(),
            version: "latest".to_string(),
            license: None,
            homepage_url: None,
            content_url: None,
            sha256: None,
            recommended: false,
            source: default_source(),
            repo: None,
            path: None,
            git_ref: None,
            featured: false,
            installs: None,
        }
    }
}

impl SkillMarketEntry {
    pub fn is_repo_skill(&self) -> bool {
        self.repo
            .as_deref()
            .map(str::trim)
            .is_some_and(|value| !value.is_empty())
    }

    /// Name of the skill folder inside its repository, used to locate `SKILL.md`.
    pub fn repo_skill_leaf(&self) -> String {
        self.path
            .as_deref()
            .map(|value| value.trim_matches('/'))
            .filter(|value| !value.is_empty())
            .and_then(|value| value.rsplit('/').next())
            .unwrap_or(self.name.as_str())
            .to_string()
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct SkillMarketIndex {
    #[serde(default = "default_schema_version")]
    schema_version: u32,
    #[serde(default, alias = "skills")]
    entries: Vec<SkillMarketEntry>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(untagged)]
enum SkillMarketIndexPayload {
    Index(SkillMarketIndex),
    Entries(Vec<SkillMarketEntry>),
}

pub struct SkillMarketService {
    index_url: String,
    cache_path: PathBuf,
    user_skill_service: UserSkillService,
    client: reqwest::Client,
    fetcher: Arc<SkillRepoFetcher>,
    catalog: SkillMarketCatalog,
    library: Arc<SkillLibraryService>,
}

impl SkillMarketService {
    pub fn new(
        skills_dir: PathBuf,
        user_skills_dir: PathBuf,
        library: Arc<SkillLibraryService>,
    ) -> Self {
        let index_url = std::env::var("CCPANES_SKILL_MARKET_INDEX_URL")
            .ok()
            .filter(|value| !value.trim().is_empty())
            .unwrap_or_else(|| DEFAULT_SKILL_MARKET_INDEX_URL.to_string());
        let client = reqwest::Client::builder()
            .timeout(Duration::from_secs(15))
            .build()
            .unwrap_or_else(|_| reqwest::Client::new());
        let fetcher = Arc::new(SkillRepoFetcher::new(client.clone()));
        let catalog = SkillMarketCatalog::new(client.clone(), fetcher.clone(), &skills_dir);
        Self {
            index_url,
            cache_path: skills_dir.join("market-index-cache.json"),
            user_skill_service: UserSkillService::new(user_skills_dir),
            client,
            fetcher,
            catalog,
            library,
        }
    }

    /// Curated index only (our `skill-market/index.json`), with disk-cache fallback.
    pub async fn list_market_entries(&self) -> AppResult<Vec<SkillMarketEntry>> {
        let remote = match self.fetch_index().await {
            Ok(index) => {
                self.write_cache(&index)?;
                index.entries
            }
            Err(error) => {
                warn!("[skill_market] Failed to fetch market index: {}", error);
                match self.read_cache() {
                    Ok(Some(index)) => index.entries,
                    Ok(None) => Vec::new(),
                    Err(cache_error) => return Err(cache_error),
                }
            }
        };
        Ok(Self::sorted_entries(SkillMarketCatalog::merge(
            remote,
            Self::embedded_entries(),
        )))
    }

    fn embedded_entries() -> Vec<SkillMarketEntry> {
        match Self::parse_index(EMBEDDED_SKILL_MARKET_INDEX) {
            Ok(index) => index.entries,
            Err(error) => {
                warn!("[skill_market] embedded index is invalid: {}", error);
                Vec::new()
            }
        }
    }

    /// Full browsable catalog: curated index merged with auto-discovered upstream
    /// repositories. Curated entries win on id collisions so we can override upstream metadata.
    pub async fn list_catalog(&self, refresh: bool) -> AppResult<Vec<SkillMarketEntry>> {
        let mut curated = self.list_market_entries().await?;
        for entry in &mut curated {
            let category =
                super::skill_market_catalog::normalize_category(entry.category.as_deref(), entry);
            entry.category = Some(category);
        }
        let discovered = self.catalog.discovered_entries(refresh).await;
        Ok(Self::sorted_entries(SkillMarketCatalog::merge(
            curated, discovered,
        )))
    }

    /// Local catalog filter plus a live skills.sh query, deduplicated against the catalog.
    pub async fn search(&self, query: &str) -> AppResult<Vec<SkillMarketEntry>> {
        let query = query.trim();
        let catalog = self.list_catalog(false).await?;
        if query.is_empty() {
            return Ok(catalog);
        }
        let local = SkillMarketCatalog::filter_local(&catalog, query);
        let remote = match self.catalog.search_skills_sh(query).await {
            Ok(entries) => entries,
            Err(error) => {
                warn!("[skill_market] skills.sh search failed: {}", error);
                Vec::new()
            }
        };
        Ok(SkillMarketCatalog::merge(local, remote))
    }

    /// Fill in `description` (and resolve `path`) for entries that arrived without one.
    pub async fn describe(&self, entry: SkillMarketEntry) -> AppResult<SkillMarketEntry> {
        self.catalog.describe(entry).await
    }

    pub fn list_user_skills(&self) -> AppResult<Vec<InstalledUserSkill>> {
        self.user_skill_service.list_skills()
    }

    pub async fn install_market_skill(&self, skill_id: &str) -> AppResult<InstalledUserSkill> {
        UserSkillService::validate_skill_id(skill_id)?;
        let catalog = self.list_catalog(false).await?;
        let entry = catalog
            .into_iter()
            .find(|entry| entry.id == skill_id)
            .ok_or_else(|| {
                AppError::from(format!("Skill '{}' was not found in the market", skill_id))
            })?;
        self.install_entry(entry).await
    }

    /// Install a market entry the UI already holds (search results are not part of the
    /// cached catalog, so the caller passes the whole entry).
    pub async fn install_entry(&self, entry: SkillMarketEntry) -> AppResult<InstalledUserSkill> {
        if entry.is_repo_skill() {
            return self.install_from_repo(entry).await;
        }
        Self::validate_installable_entry(&entry)?;

        let content_url = entry.content_url.as_deref().unwrap_or_default();
        let content = self
            .client
            .get(content_url)
            .send()
            .await
            .map_err(|err| AppError::from(format!("Failed to download skill: {}", err)))?
            .error_for_status()
            .map_err(|err| AppError::from(format!("Failed to download skill: {}", err)))?
            .text()
            .await
            .map_err(|err| AppError::from(format!("Failed to read skill content: {}", err)))?;
        if content.trim().is_empty() {
            return Err(AppError::from("Downloaded skill content is empty"));
        }

        let actual_sha = hex_sha256(&content);
        let expected_sha = entry.sha256.as_deref().unwrap_or_default();
        if !actual_sha.eq_ignore_ascii_case(expected_sha) {
            return Err(AppError::from(format!(
                "Skill checksum mismatch: expected {}, got {}",
                expected_sha, actual_sha
            )));
        }

        let installed = InstalledUserSkill {
            id: entry.id,
            name: entry.name,
            description: entry.description,
            category: entry.category,
            tags: entry.tags,
            version: entry.version,
            license: entry.license,
            homepage_url: entry.homepage_url,
            source_url: entry.content_url,
            content_sha256: actual_sha,
            installed_at: chrono::Utc::now().to_rfc3339(),
            file_path: None,
            provenance: None,
            gone: false,
        };
        self.user_skill_service.write_skill(&installed, &content)?;
        self.user_skill_service
            .read_skill(&installed.id)?
            .map(|content| content.skill)
            .ok_or_else(|| AppError::from("Installed skill could not be read back"))
    }

    /// Download a whole skill folder (`SKILL.md` + scripts/references/assets) into the user
    /// skills directory through the skill library, which stages the files, records the
    /// provenance (repo/path/commit/treeHash) and swaps the folder in atomically — so market
    /// installs can be checked for updates like pasted ones.
    async fn install_from_repo(&self, entry: SkillMarketEntry) -> AppResult<InstalledUserSkill> {
        UserSkillService::validate_skill_id(&entry.id)?;
        if entry.name.trim().is_empty() {
            return Err(AppError::from("Market skill name cannot be empty"));
        }
        let (repo, listing, skill_dir, files) = self.resolve_repo_skill(&entry).await?;
        let leaf = entry.repo_skill_leaf();
        let request = GithubDirInstall {
            repo: &repo,
            listing: &listing,
            skill_dir: &skill_dir,
            files: &files,
            git_ref: entry.git_ref.as_deref(),
            id: &entry.id,
        };
        let installed = self
            .library
            .install_github_dir(request, |skill_md, provenance| {
                Self::repo_skill_metadata(&entry, &repo, &leaf, skill_md, provenance)
            })
            .await?;
        info!(
            "[skill_market] installed repo skill id={} repo={} dir={} files={}",
            entry.id,
            repo.slug(),
            skill_dir,
            files.len()
        );
        Ok(installed)
    }

    fn repo_skill_metadata(
        entry: &SkillMarketEntry,
        repo: &RepoRef,
        leaf: &str,
        skill_md: &str,
        provenance: SkillProvenance,
    ) -> InstalledUserSkill {
        let (parsed_name, parsed_description) = parse_skill_metadata(skill_md, leaf);
        let license = entry
            .license
            .clone()
            .or_else(|| skill_frontmatter_field(skill_md, "license"));
        let pinned = provenance
            .commit
            .clone()
            .unwrap_or_else(|| "HEAD".to_string());
        let short_ref: String = pinned.chars().take(12).collect();
        let skill_dir = provenance.path.clone().unwrap_or_default();
        let source_url = if skill_dir.is_empty() {
            format!("{}/tree/{}", repo.homepage(), pinned)
        } else {
            format!("{}/tree/{}/{}", repo.homepage(), pinned, skill_dir)
        };
        InstalledUserSkill {
            id: entry.id.clone(),
            name: if entry.name.trim().is_empty() {
                parsed_name
            } else {
                entry.name.clone()
            },
            description: entry.description.clone().or(parsed_description),
            category: entry.category.clone(),
            tags: entry.tags.clone(),
            version: if entry.version.trim().is_empty() || entry.version == "latest" {
                short_ref
            } else {
                entry.version.clone()
            },
            license,
            homepage_url: entry.homepage_url.clone().or_else(|| Some(repo.homepage())),
            source_url: Some(source_url),
            content_sha256: hex_sha256(skill_md),
            installed_at: chrono::Utc::now().to_rfc3339(),
            file_path: None,
            provenance: Some(provenance),
            gone: false,
        }
    }

    /// Download a repository skill folder into an arbitrary `target` directory (used for
    /// installing straight into a project's `.claude/skills/<name>` etc.). Only the skill's
    /// own files are written — no CC-Panes metadata — so the result is safe to commit.
    pub async fn install_entry_to_dir(
        &self,
        entry: &SkillMarketEntry,
        target: &Path,
    ) -> AppResult<usize> {
        if !entry.is_repo_skill() {
            return Err(AppError::from(
                "Only repository-backed market entries can be installed into a project",
            ));
        }
        self.download_repo_skill_to(entry, target).await
    }

    /// List the repository and pick the skill folder plus the files to download.
    async fn resolve_repo_skill(
        &self,
        entry: &SkillMarketEntry,
    ) -> AppResult<(RepoRef, RepoListing, String, Vec<String>)> {
        let repo = SkillRepoFetcher::parse_repo(entry.repo.as_deref().unwrap_or_default())?;
        let listing = self
            .fetcher
            .list_files(&repo, entry.git_ref.as_deref())
            .await?;
        let leaf = entry.repo_skill_leaf();
        let skill_dir = listing
            .locate_skill_dir(entry.path.as_deref(), &leaf)
            .or_else(|| listing.locate_skill_dir(None, &entry.id))
            .ok_or_else(|| {
                AppError::from(format!(
                    "Could not find {}/SKILL.md in {}",
                    leaf,
                    repo.slug()
                ))
            })?;
        let files = Self::select_repo_files(&listing, &skill_dir)?;
        Ok((repo, listing, skill_dir, files))
    }

    /// Resolve, download and atomically place a repo skill folder at `target`. Files land in
    /// a sibling staging folder first so a failed download never leaves a half-installed skill.
    async fn download_repo_skill_to(
        &self,
        entry: &SkillMarketEntry,
        target: &Path,
    ) -> AppResult<usize> {
        let (repo, listing, skill_dir, files) = self.resolve_repo_skill(entry).await?;

        let parent = target
            .parent()
            .ok_or_else(|| AppError::from("Install target has no parent directory"))?;
        std::fs::create_dir_all(parent)?;
        let leaf_name = target
            .file_name()
            .and_then(|name| name.to_str())
            .ok_or_else(|| AppError::from("Install target has no folder name"))?;
        let staging = parent.join(format!(".staging-{}", leaf_name));
        let _ = std::fs::remove_dir_all(&staging);
        std::fs::create_dir_all(&staging)?;

        let download = self
            .download_repo_files(&repo, &listing, &skill_dir, &files, &staging)
            .await;
        if let Err(error) = download {
            let _ = std::fs::remove_dir_all(&staging);
            return Err(error);
        }
        if target.exists() {
            std::fs::remove_dir_all(target)?;
        }
        std::fs::rename(&staging, target)?;
        Ok(files.len())
    }

    /// Pick the files to download for a skill folder, enforcing size/count limits. Oversized
    /// helper files are skipped with a warning; an oversized or missing SKILL.md is fatal.
    fn select_repo_files(listing: &RepoListing, skill_dir: &str) -> AppResult<Vec<String>> {
        let candidates: Vec<(&str, Option<u64>)> = if skill_dir.is_empty() {
            listing
                .files
                .iter()
                .map(|file| (file.path.as_str(), file.size))
                .collect()
        } else {
            listing
                .files_under(skill_dir)
                .into_iter()
                .map(|file| (file.path.as_str(), file.size))
                .collect()
        };
        let skill_md_path = if skill_dir.is_empty() {
            "SKILL.md".to_string()
        } else {
            format!("{}/SKILL.md", skill_dir)
        };
        if !candidates.iter().any(|(path, _)| *path == skill_md_path) {
            return Err(AppError::from(format!("{} does not exist", skill_md_path)));
        }

        let mut selected = Vec::new();
        let mut total: u64 = 0;
        for (path, size) in candidates {
            if path.split('/').any(|segment| segment == ".git") {
                continue;
            }
            let size = size.unwrap_or(0);
            if size > MAX_REPO_SKILL_FILE_BYTES {
                if path == skill_md_path {
                    return Err(AppError::from("SKILL.md is unreasonably large"));
                }
                warn!(
                    "[skill_market] skipping oversized skill file {} ({} bytes)",
                    path, size
                );
                continue;
            }
            if selected.len() >= MAX_REPO_SKILL_FILES {
                return Err(AppError::from(format!(
                    "Skill folder has more than {} files; refusing to install",
                    MAX_REPO_SKILL_FILES
                )));
            }
            total += size;
            if total > MAX_REPO_SKILL_TOTAL_BYTES {
                return Err(AppError::from(format!(
                    "Skill folder exceeds {} MB; refusing to install",
                    MAX_REPO_SKILL_TOTAL_BYTES / (1024 * 1024)
                )));
            }
            selected.push(path.to_string());
        }
        Ok(selected)
    }

    /// Download `files` into `staging`, preserving the layout relative to `skill_dir`.
    /// Returns the SKILL.md text.
    async fn download_repo_files(
        &self,
        repo: &RepoRef,
        listing: &RepoListing,
        skill_dir: &str,
        files: &[String],
        staging: &Path,
    ) -> AppResult<String> {
        let prefix = if skill_dir.is_empty() {
            String::new()
        } else {
            format!("{}/", skill_dir)
        };
        let results: Vec<AppResult<(String, Vec<u8>)>> = stream::iter(files.iter().cloned())
            .map(|path| async move {
                let bytes = self.fetcher.fetch_bytes(repo, listing, &path).await?;
                Ok((path, bytes))
            })
            .buffer_unordered(REPO_DOWNLOAD_CONCURRENCY)
            .collect()
            .await;

        let mut skill_md = None;
        for result in results {
            let (path, bytes) = result?;
            let relative = path.strip_prefix(&prefix).unwrap_or(&path);
            if !SkillRepoFetcher::is_safe_relative_path(relative) {
                return Err(AppError::from(format!(
                    "Refusing unsafe skill path '{}'",
                    relative
                )));
            }
            let destination = staging.join(relative.replace('/', std::path::MAIN_SEPARATOR_STR));
            if let Some(parent) = destination.parent() {
                std::fs::create_dir_all(parent)?;
            }
            if relative == "SKILL.md" {
                let text = String::from_utf8(bytes.clone())
                    .map_err(|_| AppError::from("SKILL.md is not valid UTF-8"))?;
                if text.trim().is_empty() {
                    return Err(AppError::from("Downloaded SKILL.md is empty"));
                }
                skill_md = Some(text);
            }
            std::fs::write(&destination, bytes)?;
        }
        skill_md.ok_or_else(|| AppError::from("SKILL.md was not downloaded"))
    }

    pub fn remove_user_skill(&self, skill_id: &str) -> AppResult<bool> {
        self.user_skill_service.remove_skill(skill_id)
    }

    async fn fetch_index(&self) -> AppResult<SkillMarketIndex> {
        debug!(
            "[skill_market] fetching curated index from {}",
            self.index_url
        );
        let text = self
            .client
            .get(&self.index_url)
            .send()
            .await
            .map_err(|err| AppError::from(format!("Failed to fetch skill market index: {}", err)))?
            .error_for_status()
            .map_err(|err| AppError::from(format!("Failed to fetch skill market index: {}", err)))?
            .text()
            .await
            .map_err(|err| AppError::from(format!("Failed to read skill market index: {}", err)))?;
        Self::parse_index(&text)
    }

    fn parse_index(content: &str) -> AppResult<SkillMarketIndex> {
        let payload: SkillMarketIndexPayload = serde_json::from_str(content)
            .map_err(|err| AppError::from(format!("Invalid skill market index: {}", err)))?;
        let index = match payload {
            SkillMarketIndexPayload::Index(index) => index,
            SkillMarketIndexPayload::Entries(entries) => SkillMarketIndex {
                schema_version: default_schema_version(),
                entries,
            },
        };
        Ok(index)
    }

    fn read_cache(&self) -> AppResult<Option<SkillMarketIndex>> {
        if !self.cache_path.is_file() {
            return Ok(None);
        }
        let content = std::fs::read_to_string(&self.cache_path)?;
        Self::parse_index(&content).map(Some)
    }

    fn write_cache(&self, index: &SkillMarketIndex) -> AppResult<()> {
        if let Some(parent) = self.cache_path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let content = serde_json::to_string_pretty(index).map_err(|err| {
            AppError::from(format!("Failed to serialize skill market cache: {}", err))
        })?;
        std::fs::write(&self.cache_path, content)?;
        Ok(())
    }

    fn validate_installable_entry(entry: &SkillMarketEntry) -> AppResult<()> {
        UserSkillService::validate_skill_id(&entry.id)?;
        if entry.name.trim().is_empty() {
            return Err(AppError::from("Market skill name cannot be empty"));
        }
        if entry.version.trim().is_empty() {
            return Err(AppError::from("Market skill version cannot be empty"));
        }
        for (label, value) in [
            ("license", entry.license.as_deref()),
            ("contentUrl", entry.content_url.as_deref()),
            ("sha256", entry.sha256.as_deref()),
        ] {
            if value
                .map(str::trim)
                .filter(|value| !value.is_empty())
                .is_none()
            {
                return Err(AppError::from(format!(
                    "Market skill '{}' is missing {}",
                    entry.id, label
                )));
            }
        }
        Ok(())
    }

    fn sorted_entries(mut entries: Vec<SkillMarketEntry>) -> Vec<SkillMarketEntry> {
        entries.sort_by(|left, right| {
            right
                .recommended
                .cmp(&left.recommended)
                .then_with(|| {
                    left.category
                        .as_deref()
                        .unwrap_or_default()
                        .cmp(right.category.as_deref().unwrap_or_default())
                })
                .then_with(|| {
                    left.name
                        .to_ascii_lowercase()
                        .cmp(&right.name.to_ascii_lowercase())
                })
        });
        entries
    }
}

fn default_schema_version() -> u32 {
    1
}

fn hex_sha256(content: &str) -> String {
    let digest = Sha256::digest(content.as_bytes());
    digest.iter().map(|byte| format!("{:02x}", byte)).collect()
}

#[cfg(test)]
#[path = "skill_market_service_tests.rs"]
mod tests;
