//! 项目的机器本地缓存目录：`<data_dir>/project-cache/<slug>-<hash>/`。
//!
//! 历史快照、journal、hooks 状态这类「换台机器就没意义」的东西以前落在
//! `<project>/.ccpanes/.cache/`，只靠 `.ccpanes/.gitignore` 挡住 git。项目放在
//! Synology Drive / iCloud / Dropbox / OneDrive 这类同步盘里时，几万个快照文件会把同步
//! 客户端压垮（实测单个工作空间 2.8 万个 blob，伴随 ESTALE、dataless 占位符读不出来）。
//! 所以这些缓存改落 CC-Panes 自己的数据目录，项目里只留团队共享内容。
//!
//! 所有进程（桌面端、web、daemon、cli-hook、ctl）必须算出同一个目录：
//! - 数据目录：进程启动时用 [`set_process_data_dir`] 登记（桌面端 / web / daemon 的数据
//!   目录来自设置，可能不同于环境变量）；没登记的进程（hook、ctl）走
//!   [`DataDirResolver::from_env`]——会话启动时 `CC_PANES_DATA_DIR` 已下发，两边一致。
//! - key：[`project_cache_key`]，只依赖路径字符串，不碰文件系统（不 canonicalize，
//!   否则同步盘上的占位符会被触发下载）。

use std::path::{Path, PathBuf};
use std::sync::{OnceLock, RwLock};

use sha2::{Digest, Sha256};

use crate::{identity_key, DataDirResolver};

/// `<data_dir>` 下的根目录名。
pub const PROJECT_CACHE_DIR_NAME: &str = "project-cache";
/// key 目录里记录原始项目路径的诊断文件。
pub const PROJECT_PATH_MARKER_FILE: &str = "project-path.txt";

const SLUG_MAX_CHARS: usize = 32;
const HASH_HEX_CHARS: usize = 16;

static PROCESS_DATA_DIR: RwLock<Option<PathBuf>> = RwLock::new(None);

/// 登记本进程实际使用的数据目录（桌面端 / web / daemon 在构造 `AppPaths` 后调用）。
pub fn set_process_data_dir(data_dir: impl Into<PathBuf>) {
    let mut guard = PROCESS_DATA_DIR
        .write()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    *guard = Some(data_dir.into());
}

/// 已登记的数据目录；没登记时按环境变量 / 构建类型解析（与 hook、ctl 同口径）。
///
/// 开了 `test-isolated-cache`（各 crate 只在 dev-dependencies 里打开）时，没登记就改用
/// 本进程独占的临时目录：测试常在 CC-Panes 会话里跑，继承的 `CC_PANES_DATA_DIR` 指向用户
/// 真实的数据目录，按环境变量解析会把测试缓存写进去。
pub fn process_data_dir() -> PathBuf {
    if let Some(dir) = PROCESS_DATA_DIR
        .read()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .clone()
    {
        return dir;
    }
    if cfg!(feature = "test-isolated-cache") {
        let mut guard = PROCESS_DATA_DIR
            .write()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        return guard.get_or_insert_with(test_isolated_data_dir).clone();
    }
    DataDirResolver::from_env().data_dir()
}

fn test_isolated_data_dir() -> PathBuf {
    std::env::temp_dir().join(format!("cc-panes-test-data-{}", std::process::id()))
}

/// 是否已经有人登记过数据目录（测试用它决定要不要装临时根）。
pub fn process_data_dir_is_set() -> bool {
    PROCESS_DATA_DIR
        .read()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .is_some()
}

/// `<data_dir>/project-cache`
pub fn project_cache_root_in(data_dir: &Path) -> PathBuf {
    data_dir.join(PROJECT_CACHE_DIR_NAME)
}

/// `<data_dir>/project-cache/<key>`
pub fn project_cache_dir_in(data_dir: &Path, project_path: &Path) -> PathBuf {
    project_cache_root_in(data_dir).join(project_cache_key(project_path))
}

/// 本进程视角下项目的机器本地缓存目录。
pub fn project_cache_dir(project_path: &Path) -> PathBuf {
    project_cache_dir_in(&process_data_dir(), project_path)
}

impl DataDirResolver {
    /// `<data_dir>/project-cache/<key>`
    pub fn project_cache_dir(&self, project_path: &Path) -> PathBuf {
        project_cache_dir_in(&self.data_dir(), project_path)
    }
}

/// `<slug>-<hash>`：slug 取项目目录名（ASCII 安全、≤ 32 字符），hash 是规范化路径的
/// SHA-256 前 16 个十六进制字符。
pub fn project_cache_key(project_path: &Path) -> String {
    let identity = project_cache_identity(&project_path.to_string_lossy());
    let digest = Sha256::digest(identity.as_bytes());
    let hash: String = digest
        .iter()
        .take(HASH_HEX_CHARS / 2)
        .map(|byte| format!("{byte:02x}"))
        .collect();
    format!("{}-{hash}", project_cache_slug(&identity))
}

/// 参与哈希的规范化路径。
///
/// - 统一分隔符、去掉尾分隔符、剥安全的 `\\?\` 前缀；盘符路径 / `/mnt/<x>` / 指向挂载盘的
///   WSL UNC 统一为 `d:\...`（[`identity_key`]），WSL 里的 hook 与 Windows 桌面端才能对上；
/// - WSL 进程里看到的 Linux 路径（`/home/u/x`）先换成 `\\wsl.localhost\<distro>\...`，
///   与 Windows 侧看到的同一个目录对齐；
/// - macOS 默认文件系统大小写不敏感，整串小写；普通 UNC、Linux 路径保持原样。
pub fn project_cache_identity(raw: &str) -> String {
    let host_view = wsl_host_view(raw);
    let key = identity_key(host_view.as_deref().unwrap_or(raw));
    if cfg!(target_os = "macos") && key.starts_with('/') {
        key.to_lowercase()
    } else {
        key
    }
}

fn wsl_host_view(raw: &str) -> Option<String> {
    if !raw.starts_with('/') || raw.starts_with("/mnt/") || !running_under_wsl_cached() {
        return None;
    }
    let distro = std::env::var("WSL_DISTRO_NAME").ok()?;
    let distro = distro.trim();
    if distro.is_empty() {
        return None;
    }
    Some(format!(
        r"\\wsl.localhost\{distro}{}",
        raw.replace('/', "\\")
    ))
}

fn running_under_wsl_cached() -> bool {
    static UNDER_WSL: OnceLock<bool> = OnceLock::new();
    *UNDER_WSL.get_or_init(crate::running_under_wsl)
}

fn project_cache_slug(identity: &str) -> String {
    let base = identity
        .trim_end_matches(['/', '\\'])
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or_default();
    let mut slug = String::with_capacity(SLUG_MAX_CHARS);
    let mut last_dash = false;
    for ch in base.chars() {
        let mapped = if ch.is_ascii_alphanumeric() || ch == '_' || ch == '.' {
            Some(ch.to_ascii_lowercase())
        } else {
            None
        };
        match mapped {
            Some(ch) => {
                slug.push(ch);
                last_dash = false;
            }
            None if !last_dash => {
                slug.push('-');
                last_dash = true;
            }
            None => {}
        }
        if slug.len() >= SLUG_MAX_CHARS {
            break;
        }
    }
    let slug = slug.trim_matches(['-', '.']).to_string();
    if slug.is_empty() {
        "project".to_string()
    } else {
        slug
    }
}

#[cfg(test)]
#[path = "project_cache_tests.rs"]
mod tests;
