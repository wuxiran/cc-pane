//! 找到一个会话对应的会话文件，包括 WSL 发行版里的。

use super::context::{valid_context_session_id, ContextRequest};
use super::UsageStatsService;
use crate::services::cli_sessions::{
    collect_jsonl_files_limited, session_roots, store, RootContext, RootPurpose,
};
use std::path::PathBuf;

const MAX_CONTEXT_SCAN_FILES: usize = 20_000;

pub(super) fn find_context_session_file(
    service: &UsageStatsService,
    request: &ContextRequest,
) -> Option<PathBuf> {
    context_session_roots(service, &request.cli, &request.record)
        .iter()
        .find_map(|root| {
            collect_jsonl_files_limited(root, MAX_CONTEXT_SCAN_FILES)
                .into_iter()
                .find(|path| request.context.is_session_file(path, &request.resume_id))
        })
}

pub(super) fn context_session_roots(
    service: &UsageStatsService,
    cli: &str,
    record: &crate::repository::LaunchRecord,
) -> Vec<PathBuf> {
    let Some(store) = store(cli) else {
        return Vec::new();
    };
    if record.runtime_kind.eq_ignore_ascii_case("wsl") {
        let distro = record
            .wsl_distro
            .as_deref()
            .map(str::trim)
            .unwrap_or_default();
        let cwd = record.launch_cwd.as_deref().unwrap_or(&record.project_path);
        let cached_default_user = service.wsl_distros.lock().ok().and_then(|distros| {
            distros
                .iter()
                .find(|entry| entry.name.eq_ignore_ascii_case(distro))
                .and_then(|entry| entry.default_user.clone())
        });
        return wsl_home_from_cwd(distro, cwd)
            .or_else(|| wsl_home_from_user(distro, cached_default_user.as_deref()))
            .map(|wsl_home| store.home_roots(&wsl_home))
            .unwrap_or_default();
    }
    // 会话可能跑在某个登录账号或供应商的目录里。按 session id 精确匹配，多找几个目录不会认错会话。
    let mut ctx = RootContext::from_process().with_extra_account_dirs(service.extra_account_dirs());
    if let Some(providers) = service.provider_service.as_ref() {
        let provider_dir = record
            .provider_id
            .as_deref()
            .and_then(|id| providers.get_provider(id.trim()))
            .and_then(|provider| provider.config_dir);
        ctx = ctx
            .with_provider_config_dir(provider_dir.map(PathBuf::from))
            .with_providers(&providers.list_providers());
    }
    session_roots(store, &ctx, RootPurpose::Lookup)
        .into_iter()
        .map(|root| root.dir)
        .collect()
}

pub(super) fn wsl_home_from_cwd(distro: &str, cwd: &str) -> Option<PathBuf> {
    if !valid_wsl_distro(distro) {
        return None;
    }
    let normalized = cwd.replace('\\', "/");
    let home_user = normalized
        .strip_prefix("/home/")
        .and_then(|value| value.split('/').next())
        .filter(|value| !value.is_empty())
        .map(str::to_string)
        .or_else(|| {
            let lower = normalized.to_ascii_lowercase();
            let marker = format!("//wsl.localhost/{}/home/", distro.to_ascii_lowercase());
            let start = lower.strip_prefix(&marker)?;
            let offset = normalized.len() - start.len();
            normalized[offset..]
                .split('/')
                .next()
                .filter(|value| !value.is_empty())
                .map(str::to_string)
        })?;
    if !valid_context_session_id(&home_user) {
        return None;
    }
    Some(PathBuf::from(format!(
        r"\\wsl$\{}\home\{}",
        distro, home_user
    )))
}

fn wsl_home_from_user(distro: &str, user: Option<&str>) -> Option<PathBuf> {
    let user = user?.trim();
    if !valid_wsl_distro(distro) || !valid_context_session_id(user) {
        return None;
    }
    let home = if user.eq_ignore_ascii_case("root") {
        format!(r"\\wsl$\{}\root", distro)
    } else {
        format!(r"\\wsl$\{}\home\{}", distro, user)
    };
    Some(PathBuf::from(home))
}

fn valid_wsl_distro(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 64
        && value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.'))
}
