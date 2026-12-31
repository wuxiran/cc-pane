//! 写路由策略：deny-by-default（docs/123「S2b 记录」，Codex S2 路由审计）。
//!
//! [`ROUTE_POLICY`] 按「方法 + 路由模板」逐条登记 web 注册的**每一条**路由（含免鉴权的
//! `/api/health`、`/api/device/*`、`/api/auth/*`），共三类：
//! - [`RouteClass::Read`]：不写 data.db（GET，以及用 POST 承载请求体的查询，例如
//!   `POST /api/todos/query`——按精确路径登记，**没有**「以 `/query` 结尾就放行」之类的前缀豁免）；
//! - [`RouteClass::WriteAllowed`]：有写操作，但不写 data.db（文件、进程、git、钥匙串、
//!   记忆库 memory.db、转给桌面的代理），data.db 只读时照常放行；
//! - [`RouteClass::DbWrite`]：会写 data.db（直接或经服务间接），data.db 只读时在 handler
//!   之前返回 `503 DB_READ_ONLY`；
//! - [`RouteClass::DbCacheRebuild`]：重扫日志、写 data.db（会话索引、用量统计，以及 Pi / OMP
//!   会话绑定到启动历史），耗时不定。只读时同样 503，但放行后**不持路由许可**：扫描里每次
//!   写库各取一个短许可（`BackgroundWriteGate`，与后台扫描同一套），取不到（只读、待只读、
//!   正在切换）就停下，读日志、解析期间不挡切换。
//!
//! **没登记的路由一律按 `DbWrite` 处理**（新路由默认受限）；`route_policy_tests` 穷举
//! 路由注册源码，表和注册不一致就失败。
//!
//! `DbWrite` 的守卫（Codex S2b 复审 MUST-FIX 2、3）：
//! - 先读完请求体、**再**取 [`crate::db_access::WritePermit`]：慢上传不占许可；
//! - handler 在独立的 tokio 任务里跑完，许可跟着它走：客户端断开只丢掉响应，
//!   不会出现「许可已释放、`spawn_blocking` 里的写还在跑」，切换照样等它结束。
//!
//! 随附模式之外（migrate 模式）守卫直接放行，行为与 S2b 之前相同。

use axum::{
    body::{Body, Bytes},
    extract::{FromRequest, MatchedPath, State},
    http::{Method, Request, StatusCode},
    middleware::Next,
    response::{IntoResponse, Response},
    Json,
};
use cc_panes_core::repository::{FollowerAccess, FollowerStatus};

use crate::state::AppState;

/// data.db 只读时拒绝写请求的错误码。
pub const DB_READ_ONLY_CODE: &str = "DB_READ_ONLY";

/// 一条路由对 data.db 的效果。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RouteClass {
    Read,
    WriteAllowed,
    DbWrite,
    DbCacheRebuild,
}

/// 路由方法。`Any` 对应 `axum::routing::any`（转给桌面的代理）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum RouteMethod {
    Get,
    Post,
    Put,
    Patch,
    Delete,
    Any,
}

impl RouteMethod {
    #[cfg(test)]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Get => "GET",
            Self::Post => "POST",
            Self::Put => "PUT",
            Self::Patch => "PATCH",
            Self::Delete => "DELETE",
            Self::Any => "ANY",
        }
    }

    fn of(method: &Method) -> Option<Self> {
        match *method {
            // axum 让 GET 路由同时应答 HEAD。
            Method::GET | Method::HEAD => Some(Self::Get),
            Method::POST => Some(Self::Post),
            Method::PUT => Some(Self::Put),
            Method::PATCH => Some(Self::Patch),
            Method::DELETE => Some(Self::Delete),
            _ => None,
        }
    }
}

/// 表中的一条。
#[derive(Debug, Clone, Copy)]
pub struct RoutePolicy {
    pub method: RouteMethod,
    pub path: &'static str,
    pub class: RouteClass,
}

const fn r(method: RouteMethod, path: &'static str, class: RouteClass) -> RoutePolicy {
    RoutePolicy {
        method,
        path,
        class,
    }
}

use RouteClass::{DbCacheRebuild, DbWrite, Read, WriteAllowed};
use RouteMethod::{
    Any as ANY, Delete as DELETE, Get as GET, Patch as PATCH, Post as POST, Put as PUT,
};

/// 每条注册路由的分类。顺序与 `routes/mod.rs` 的注册顺序一致；
/// `fork_review.rs`、`task_verification.rs` 挂在 `/api` 下，写全路径。
#[rustfmt::skip]
pub const ROUTE_POLICY: &[RoutePolicy] = &[
    r(POST, "/api/sessions", DbWrite),
    r(POST, "/api/terminal/path-link/resolve", Read),
    r(DELETE, "/api/launches/{launch_id}", WriteAllowed),
    r(GET, "/api/sessions", Read),
    r(POST, "/api/sessions/prepare-claude-relaunch", WriteAllowed),
    r(GET, "/api/sessions/adoption-snapshot", Read),
    r(GET, "/api/sessions/live-by-resume", Read),
    r(GET, "/api/sessions/{id}/status", Read),
    r(GET, "/api/sessions/{id}/output", Read),
    r(GET, "/api/sessions/{id}/snapshot", Read),
    r(GET, "/api/sessions/{id}/recovery-snapshot", Read),
    r(POST, "/api/sessions/{id}/write", WriteAllowed),
    r(POST, "/api/sessions/{id}/submit", WriteAllowed),
    r(POST, "/api/sessions/{id}/resize", WriteAllowed),
    r(POST, "/api/sessions/{id}/switch-profile", WriteAllowed),
    r(POST, "/api/sessions/{id}/adopt", DbWrite),
    r(POST, "/api/sessions/{id}/release", WriteAllowed),
    r(DELETE, "/api/sessions/{id}", WriteAllowed),
    r(GET, "/api/launch-history", Read),
    r(POST, "/api/launch-history", DbWrite),
    r(DELETE, "/api/launch-history", DbWrite),
    r(GET, "/api/launch-history/by-pty", Read),
    r(GET, "/api/launch-history/by-resume", Read),
    r(GET, "/api/launch-history/by-launch", Read),
    r(POST, "/api/launch-history/touch-by-session", DbWrite),
    r(PATCH, "/api/launch-history/by-pty/resume", DbWrite),
    r(PATCH, "/api/launch-history/by-pty/last-prompt", DbWrite),
    r(PATCH, "/api/launch-history/session-started", DbWrite),
    r(PUT, "/api/launch-history/session-started/upsert", DbWrite),
    r(DELETE, "/api/launch-history/{id}", DbWrite),
    r(PATCH, "/api/launch-history/{id}/session-id", DbWrite),
    r(PATCH, "/api/launch-history/{id}/resume-source", DbWrite),
    r(PATCH, "/api/launch-history/{id}/last-prompt", DbWrite),
    r(GET, "/api/session-state", Read),
    r(GET, "/api/terminal-sessions", Read),
    r(PUT, "/api/terminal-sessions", DbWrite),
    r(DELETE, "/api/terminal-sessions", DbWrite),
    r(POST, "/api/terminal-sessions/prune", DbWrite),
    r(GET, "/api/terminal-sessions/{session_id}/output", Read),
    r(POST, "/api/terminal-sessions/{session_id}/output", DbWrite),
    r(DELETE, "/api/terminal-sessions/{session_id}/output", DbWrite),
    r(PUT, "/api/layout-snapshot", DbWrite),
    r(GET, "/api/layout-snapshot/{profile_id}", Read),
    r(DELETE, "/api/layout-snapshot/{profile_id}", DbWrite),
    r(GET, "/api/workspace-snapshots/{workspace_id}", Read),
    r(GET, "/api/workspace-snapshots/{workspace_id}/{snapshot_id}", Read),
    r(DELETE, "/api/workspace-snapshots/{workspace_id}/{snapshot_id}", DbWrite),
    r(POST, "/api/workspace-snapshots/{workspace_id}/{snapshot_id}/restore", DbWrite),
    r(GET, "/api/git/branch", Read),
    r(GET, "/api/git/repo-info", Read),
    r(GET, "/api/git/status", Read),
    r(GET, "/api/git/file-statuses", Read),
    r(GET, "/api/git/ignored-paths", Read),
    r(GET, "/api/git/log", Read),
    r(GET, "/api/git/branches", Read),
    r(GET, "/api/git/changed-files", Read),
    r(GET, "/api/git/commit-files", Read),
    r(GET, "/api/git/branch-review", Read),
    r(POST, "/api/git/diff", Read),
    r(GET, "/api/git/conflicts", Read),
    r(GET, "/api/git/conflict-versions", Read),
    r(POST, "/api/git/resolve-conflict", WriteAllowed),
    r(POST, "/api/git/pull", WriteAllowed),
    r(POST, "/api/git/push", WriteAllowed),
    r(POST, "/api/git/fetch", WriteAllowed),
    r(POST, "/api/git/stash", WriteAllowed),
    r(POST, "/api/git/stash-pop", WriteAllowed),
    r(POST, "/api/git/clone", WriteAllowed),
    r(GET, "/api/worktrees/is-git-repo", Read),
    r(GET, "/api/worktrees", Read),
    r(POST, "/api/worktrees", WriteAllowed),
    r(POST, "/api/worktrees/fork", WriteAllowed),
    r(DELETE, "/api/worktrees", WriteAllowed),
    r(GET, "/api/runtime/cwd", Read),
    r(GET, "/api/cli-tools", Read),
    r(GET, "/api/cli-injection-profiles", Read),
    r(GET, "/api/device/info", Read),
    r(GET, "/api/auth/sessions", Read),
    r(DELETE, "/api/auth/sessions/{id}", WriteAllowed),
    r(POST, "/api/auth/revoke-others", WriteAllowed),
    r(GET, "/api/environment", Read),
    r(POST, "/api/push/register", WriteAllowed),
    r(DELETE, "/api/push/register", WriteAllowed),
    r(POST, "/api/push/watch", WriteAllowed),
    r(GET, "/api/push/status", Read),
    r(GET, "/api/project-cli-hooks", Read),
    r(PUT, "/api/project-cli-hooks", WriteAllowed),
    r(GET, "/api/processes/claude", Read),
    r(POST, "/api/processes/claude", WriteAllowed),
    r(DELETE, "/api/processes/claude/{pid}", WriteAllowed),
    r(POST, "/api/journal/session", WriteAllowed),
    r(GET, "/api/journal/index", Read),
    r(GET, "/api/journal/recent", Read),
    r(GET, "/api/claude/sessions", Read),
    r(GET, "/api/claude/sessions/all", Read),
    r(GET, "/api/codex/sessions", Read),
    r(GET, "/api/opencode/sessions", Read),
    r(GET, "/api/runner/profiles", Read),
    r(PUT, "/api/runner/profiles", DbWrite),
    r(GET, "/api/runner/profiles/{id}", Read),
    r(DELETE, "/api/runner/profiles/{id}", DbWrite),
    r(GET, "/api/runner/profiles/{profile_id}/launch-plan", Read),
    r(GET, "/api/runner/instances/active", Read),
    r(POST, "/api/runner/ports/conflicts", Read),
    r(POST, "/api/runner/instances/register-for-session", DbWrite),
    r(POST, "/api/runner/instances/register-implicit", DbWrite),
    r(POST, "/api/runner/instances/{instance_id}/port-claims", DbWrite),
    r(POST, "/api/runner/instances/{instance_id}/mark-exited", DbWrite),
    r(POST, "/api/runner/instances/{instance_id}/kill", DbWrite),
    r(POST, "/api/runner/pids/kill", WriteAllowed),
    r(GET, "/api/skills", Read),
    r(PUT, "/api/skills", WriteAllowed),
    r(DELETE, "/api/skills", WriteAllowed),
    r(POST, "/api/skills/copy", WriteAllowed),
    r(GET, "/api/skills/{name}", Read),
    r(GET, "/api/external-skills", Read),
    r(GET, "/api/user-skills", Read),
    r(DELETE, "/api/user-skills/{skill_id}", WriteAllowed),
    r(GET, "/api/skill-library", Read),
    r(GET, "/api/skill-library/found", Read),
    r(POST, "/api/skill-library/probe", Read),
    r(POST, "/api/skill-library/install", WriteAllowed),
    r(POST, "/api/skill-library/check", Read),
    r(POST, "/api/skill-library/update", WriteAllowed),
    r(POST, "/api/skill-library/remove", WriteAllowed),
    r(POST, "/api/skill-library/import", WriteAllowed),
    r(GET, "/api/skill-library/{id}", Read),
    r(GET, "/api/ssh-machines", Read),
    r(POST, "/api/ssh-machines", WriteAllowed),
    r(PUT, "/api/ssh-machines", WriteAllowed),
    r(GET, "/api/ssh-machines/{id}", Read),
    r(DELETE, "/api/ssh-machines/{id}", WriteAllowed),
    r(POST, "/api/ssh-machines/{id}/check", WriteAllowed),
    r(GET, "/api/launch-profiles", Read),
    r(POST, "/api/launch-profiles", WriteAllowed),
    r(GET, "/api/launch-profiles/{id}", Read),
    r(PUT, "/api/launch-profiles/{id}", WriteAllowed),
    r(DELETE, "/api/launch-profiles/{id}", WriteAllowed),
    r(POST, "/api/launch-profiles/{id}/default", WriteAllowed),
    r(POST, "/api/launch-profiles/preview", Read),
    r(GET, "/api/quick-commands", Read),
    r(POST, "/api/quick-commands", WriteAllowed),
    r(GET, "/api/quick-commands/project", Read),
    r(PUT, "/api/quick-commands/project", WriteAllowed),
    r(GET, "/api/quick-commands/workspace", Read),
    r(PUT, "/api/quick-commands/workspace", WriteAllowed),
    r(PUT, "/api/quick-commands/{id}", WriteAllowed),
    r(DELETE, "/api/quick-commands/{id}", WriteAllowed),
    r(GET, "/api/usage-stats", Read),
    r(GET, "/api/usage-stats/activity", Read),
    r(GET, "/api/context-usage/{pty_session_id}", Read),
    r(GET, "/api/session-cost/{pty_session_id}", Read),
    r(POST, "/api/usage-stats/input", WriteAllowed),
    r(POST, "/api/usage-stats/refresh", DbCacheRebuild),
    r(GET, "/api/session-index", Read),
    r(POST, "/api/session-index/refresh", DbCacheRebuild),
    r(GET, "/api/session-index/codex-rollout-exists", Read),
    r(POST, "/api/agent-transcript", Read),
    r(POST, "/api/memories/search", Read),
    r(GET, "/api/memories", Read),
    r(POST, "/api/memories", WriteAllowed),
    r(GET, "/api/memories/stats", Read),
    r(POST, "/api/memories/session-context", Read),
    r(POST, "/api/memories/format", Read),
    r(GET, "/api/memories/{id}", Read),
    r(PATCH, "/api/memories/{id}", WriteAllowed),
    r(DELETE, "/api/memories/{id}", WriteAllowed),
    r(GET, "/api/plans", Read),
    r(GET, "/api/plans/{file_name}", Read),
    r(DELETE, "/api/plans/{file_name}", WriteAllowed),
    r(GET, "/api/mcp/servers", Read),
    r(PUT, "/api/mcp/servers", WriteAllowed),
    r(DELETE, "/api/mcp/servers", WriteAllowed),
    r(GET, "/api/mcp/servers/{name}", Read),
    r(GET, "/api/mcp/legacy-servers", Read),
    r(POST, "/api/mcp/legacy-servers/import", WriteAllowed),
    r(GET, "/api/shared-mcp/config", Read),
    r(PATCH, "/api/shared-mcp/config", WriteAllowed),
    r(GET, "/api/shared-mcp/status", Read),
    r(PUT, "/api/shared-mcp/servers", WriteAllowed),
    r(GET, "/api/shared-mcp/agent-servers", Read),
    r(POST, "/api/shared-mcp/agent-servers/{name}/import", WriteAllowed),
    r(POST, "/api/shared-mcp/servers/import-from-claude", WriteAllowed),
    r(DELETE, "/api/shared-mcp/servers/{name}", WriteAllowed),
    r(POST, "/api/shared-mcp/servers/{name}/start", WriteAllowed),
    r(POST, "/api/shared-mcp/servers/{name}/stop", WriteAllowed),
    r(POST, "/api/shared-mcp/servers/{name}/restart", WriteAllowed),
    r(POST, "/api/local-history/init", WriteAllowed),
    r(GET, "/api/local-history/config", Read),
    r(PUT, "/api/local-history/config", WriteAllowed),
    r(POST, "/api/local-history/stop", WriteAllowed),
    r(POST, "/api/local-history/cleanup", WriteAllowed),
    r(POST, "/api/local-history/legacy-cache/cleanup", WriteAllowed),
    r(GET, "/api/local-history/files/versions", Read),
    r(GET, "/api/local-history/files/content", Read),
    r(POST, "/api/local-history/files/restore", WriteAllowed),
    r(GET, "/api/local-history/files/diff", Read),
    r(GET, "/api/local-history/files/diff-between", Read),
    r(PUT, "/api/local-history/labels", WriteAllowed),
    r(GET, "/api/local-history/labels", Read),
    r(DELETE, "/api/local-history/labels", WriteAllowed),
    r(POST, "/api/local-history/labels/restore", WriteAllowed),
    r(POST, "/api/local-history/labels/auto", WriteAllowed),
    r(GET, "/api/local-history/directory-changes", Read),
    r(GET, "/api/local-history/recent-changes", Read),
    r(GET, "/api/local-history/deleted-files", Read),
    r(POST, "/api/local-history/compress", WriteAllowed),
    r(GET, "/api/local-history/current-branch", Read),
    r(GET, "/api/local-history/file-branches", Read),
    r(GET, "/api/local-history/file-versions-by-branch", Read),
    r(GET, "/api/local-history/worktree-recent-changes", Read),
    r(GET, "/api/workspaces", Read),
    r(POST, "/api/workspaces", WriteAllowed),
    r(POST, "/api/workspaces/reorder", WriteAllowed),
    r(GET, "/api/workspace-scan", Read),
    r(GET, "/api/workspaces/{name}", Read),
    r(PUT, "/api/workspaces/{name}", WriteAllowed),
    r(DELETE, "/api/workspaces/{name}", WriteAllowed),
    r(GET, "/api/workspaces/{name}/project-path-status", Read),
    r(POST, "/api/workspaces/{name}/rename", WriteAllowed),
    r(PATCH, "/api/workspaces/{name}/alias", WriteAllowed),
    r(PATCH, "/api/workspaces/{name}/path", WriteAllowed),
    r(PATCH, "/api/workspaces/{name}/archived", WriteAllowed),
    r(PATCH, "/api/workspaces/{name}/projects/{projectId}/archived", WriteAllowed),
    r(PATCH, "/api/workspaces/{name}/provider", WriteAllowed),
    r(PATCH, "/api/workspaces/{name}/provider-account", WriteAllowed),
    r(POST, "/api/workspaces/{name}/projects", DbWrite),
    r(POST, "/api/workspaces/{name}/ssh-projects", WriteAllowed),
    r(DELETE, "/api/workspaces/{name}/projects/{project_id}", DbWrite),
    r(PATCH, "/api/workspaces/{name}/projects/{project_id}/alias", DbWrite),
    r(POST, "/api/workspace-migrations/preview", Read),
    r(POST, "/api/workspace-migrations/execute", WriteAllowed),
    r(POST, "/api/workspace-migrations/{workspace_name}/{snapshot_id}/rollback", WriteAllowed),
    r(POST, "/api/project-migrations/preview", Read),
    r(POST, "/api/project-migrations/execute", WriteAllowed),
    r(POST, "/api/project-migrations/{workspace_name}/{snapshot_id}/rollback", WriteAllowed),
    r(GET, "/api/projects", Read),
    r(POST, "/api/projects", DbWrite),
    r(GET, "/api/projects/{id}", Read),
    r(DELETE, "/api/projects/{id}", DbWrite),
    r(PATCH, "/api/projects/{id}/name", DbWrite),
    r(PATCH, "/api/projects/{id}/alias", DbWrite),
    r(POST, "/api/providers/export", WriteAllowed),
    r(GET, "/api/providers", Read),
    r(POST, "/api/providers", WriteAllowed),
    r(GET, "/api/providers/default", Read),
    r(POST, "/api/providers/default", WriteAllowed),
    r(GET, "/api/providers/secret-status", Read),
    r(GET, "/api/providers/{id}/env-preview", Read),
    r(POST, "/api/providers/{id}/credentials", Read),
    r(GET, "/api/providers/{id}/login-accounts", Read),
    r(POST, "/api/providers/{id}/login-accounts", WriteAllowed),
    r(GET, "/api/providers/{id}/accounts/{account_id}/login-status", Read),
    r(GET, "/api/providers/{id}/accounts/{account_id}/login-command", Read),
    r(DELETE, "/api/providers/{id}/accounts/{account_id}", WriteAllowed),
    r(GET, "/api/providers/{id}", Read),
    r(PUT, "/api/providers/{id}", WriteAllowed),
    r(DELETE, "/api/providers/{id}", WriteAllowed),
    r(GET, "/api/settings", Read),
    r(PUT, "/api/settings", WriteAllowed),
    r(POST, "/api/settings/web-access/password", WriteAllowed),
    r(GET, "/api/fs/list", Read),
    r(GET, "/api/fs/read", Read),
    r(GET, "/api/fs/search/files", Read),
    r(GET, "/api/fs/search/contents", Read),
    r(GET, "/api/fs/raw", Read),
    r(POST, "/api/fs/write", WriteAllowed),
    r(POST, "/api/attachments/image", WriteAllowed),
    r(POST, "/api/attachments/file", WriteAllowed),
    r(GET, "/api/transfers", Read),
    r(POST, "/api/transfers", WriteAllowed),
    r(PUT, "/api/transfers/upload", WriteAllowed),
    r(DELETE, "/api/transfers/{id}", WriteAllowed),
    r(GET, "/api/transfers/{id}/content", Read),
    r(POST, "/api/transfers/{id}/ack", WriteAllowed),
    r(POST, "/api/fs/create-file", WriteAllowed),
    r(POST, "/api/fs/create-directory", WriteAllowed),
    r(POST, "/api/fs/delete", WriteAllowed),
    r(POST, "/api/fs/rename", WriteAllowed),
    r(POST, "/api/fs/copy", WriteAllowed),
    r(POST, "/api/fs/move", WriteAllowed),
    r(GET, "/api/fs/info", Read),
    r(POST, "/api/todos", DbWrite),
    r(POST, "/api/todos/query", Read),
    r(POST, "/api/todos/reorder", DbWrite),
    r(POST, "/api/todos/batch-status", DbWrite),
    r(GET, "/api/todos/stats", Read),
    r(GET, "/api/todos/reminders", Read),
    r(GET, "/api/todos/{id}/activities", Read),
    r(GET, "/api/todos/{id}", Read),
    r(PATCH, "/api/todos/{id}", DbWrite),
    r(DELETE, "/api/todos/{id}", DbWrite),
    r(POST, "/api/todos/{id}/toggle-my-day", DbWrite),
    r(POST, "/api/todos/{id}/subtasks", DbWrite),
    r(POST, "/api/todo-subtasks/reorder", DbWrite),
    r(PATCH, "/api/todo-subtasks/{id}", DbWrite),
    r(DELETE, "/api/todo-subtasks/{id}", DbWrite),
    r(POST, "/api/todo-subtasks/{id}/toggle", DbWrite),
    r(POST, "/api/specs", DbWrite),
    r(GET, "/api/specs", Read),
    r(GET, "/api/specs/{spec_id}/content", Read),
    r(PUT, "/api/specs/{spec_id}/content", DbWrite),
    r(PATCH, "/api/specs/{spec_id}", DbWrite),
    r(DELETE, "/api/specs/{spec_id}", DbWrite),
    r(POST, "/api/specs/{spec_id}/sync-tasks", DbWrite),
    r(POST, "/api/task-bindings", DbWrite),
    r(POST, "/api/task-bindings/query", Read),
    r(GET, "/api/task-bindings/by-session", Read),
    r(GET, "/api/task-bindings/{id}", Read),
    r(PATCH, "/api/task-bindings/{id}", DbWrite),
    r(PATCH, "/api/task-bindings/{id}/merge-patch", DbWrite),
    r(DELETE, "/api/task-bindings/{id}", DbWrite),
    r(DELETE, "/api/task-bindings/{id}/cascade", DbWrite),
    r(POST, "/api/plan-collaboration/leader", DbWrite),
    r(POST, "/api/plan-collaboration/worker", DbWrite),
    r(POST, "/api/plan-collaboration/child", DbWrite),
    r(GET, "/api/plan-collaboration", Read),
    r(POST, "/api/plan-collaboration/reconcile", DbWrite),
    r(POST, "/api/acp/handoff", WriteAllowed),
    r(ANY, "/api/acp/{*rest}", WriteAllowed),
    r(GET, "/api/bots", Read),
    r(ANY, "/api/bots/{*rest}", WriteAllowed),
    r(GET, "/api/contacts", Read),
    r(ANY, "/api/contacts/{*rest}", WriteAllowed),
    r(GET, "/api/automations", Read),
    r(POST, "/api/automations", WriteAllowed),
    r(ANY, "/api/automations/{*rest}", WriteAllowed),
    r(GET, "/api/tab-schedules", Read),
    r(POST, "/api/tab-schedules", DbWrite),
    r(POST, "/api/tab-schedules/preview", Read),
    r(PUT, "/api/tab-schedules/{id}", DbWrite),
    r(DELETE, "/api/tab-schedules/{id}", DbWrite),
    r(POST, "/api/tab-schedules/{id}/enabled", DbWrite),
    r(POST, "/api/tab-schedules/{id}/run", DbWrite),
    r(GET, "/api/tab-schedules/{id}/runs", Read),
    r(GET, "/api/workflow-approvals", Read),
    // This process never writes the workflow DB. Only the active host can.
    r(POST, "/api/workflow-approvals/approve", WriteAllowed),
    r(GET, "/ws/{session_id}", Read),
    r(GET, "/ws/acp/{chat_id}", Read),
    r(GET, "/api/health", Read),
    r(POST, "/api/device/pair", WriteAllowed),
    r(POST, "/api/device/challenge", WriteAllowed),
    r(GET, "/api/auth/status", Read),
    r(POST, "/api/auth/login", WriteAllowed),
    r(POST, "/api/auth/logout", WriteAllowed),
    r(GET, "/api/fork-reviews", Read),
    r(POST, "/api/fork-reviews/prepare", WriteAllowed),
    r(GET, "/api/fork-reviews/{id}", Read),
    r(POST, "/api/fork-reviews/{id}/apply", WriteAllowed),
    r(GET, "/api/task-bindings/{id}/verification", Read),
    // 只写证据文件（数据目录下的 task-verification/），data.db 只读。
    r(POST, "/api/task-bindings/{id}/verification/run", WriteAllowed),
    r(POST, "/api/task-bindings/{id}/completion/criteria", DbWrite),
    r(POST, "/api/task-bindings/{id}/completion/accept", DbWrite),
];

/// 按「方法 + 路由模板」查分类。精确方法优先，其次 `ANY`；**查不到按 `DbWrite`**。
pub fn classify(method: &Method, matched_path: Option<&str>) -> RouteClass {
    let (Some(path), Some(method)) = (matched_path, RouteMethod::of(method)) else {
        return RouteClass::DbWrite;
    };
    let lookup = |wanted: RouteMethod| {
        ROUTE_POLICY
            .iter()
            .find(|entry| entry.method == wanted && entry.path == path)
            .map(|entry| entry.class)
    };
    lookup(method)
        .or_else(|| lookup(RouteMethod::Any))
        .unwrap_or(RouteClass::DbWrite)
}

/// `503 DB_READ_ONLY` 响应体。
pub fn read_only_response(status: &FollowerStatus) -> Response {
    let reason = match status.access {
        FollowerAccess::ReadOnly(reason) => reason,
        // 调用方只在只读时构造；万一传入可写，按「无法确认」报。
        FollowerAccess::ReadWrite => cc_panes_core::repository::ReadOnlyReason::VerificationFailed,
    };
    (
        StatusCode::SERVICE_UNAVAILABLE,
        Json(serde_json::json!({
            "code": DB_READ_ONLY_CODE,
            "message": format!(
                "CC-Panes Web is read-only (data.db schema v{}, this server needs v{}..=v{}): {}",
                status.schema_version,
                status.min,
                status.max,
                crate::db_access::read_only_hint(reason)
            ),
            "reason": crate::db_access::reason_label(reason),
            "schemaVersion": status.schema_version,
            "minSchemaVersion": status.min,
            "maxSchemaVersion": status.max,
        })),
    )
        .into_response()
}

/// 路由守卫：`DbWrite`、`DbCacheRebuild` 路由在 data.db 只读时直接拒绝，handler 一行都不执行。
/// `DbWrite` 放行时读完请求体再取写许可，handler 在独立任务里跑完才释放许可。
pub async fn guard(State(state): State<AppState>, request: Request<Body>, next: Next) -> Response {
    if !state.db_access.is_restricted() {
        return next.run(request).await;
    }
    let matched = request
        .extensions()
        .get::<MatchedPath>()
        .map(|path| path.as_str().to_owned());
    match classify(request.method(), matched.as_deref()) {
        RouteClass::Read | RouteClass::WriteAllowed => next.run(request).await,
        RouteClass::DbCacheRebuild => match state.db_access.begin_write().await {
            Ok(permit) => {
                drop(permit);
                next.run(request).await
            }
            Err(status) => read_only_response(&status),
        },
        RouteClass::DbWrite => guard_db_write(&state, request, next).await,
    }
}

async fn guard_db_write(state: &AppState, request: Request<Body>, next: Next) -> Response {
    // 只读时不必读请求体（预检会当场重查一次，桌面刚迁移完照样放行）。
    match state.db_access.begin_write().await {
        Ok(permit) => drop(permit),
        Err(status) => return read_only_response(&status),
    }
    // 请求体在取许可之前读完。用 axum 的 `Bytes` 提取器读：上限和拒绝码（413/400）与
    // handler 自己的 `Json`/`Bytes` 提取器相同——守卫在路由级 `DefaultBodyLimit` 之外，
    // 所以给 `DbWrite` 路由单独放宽上限时要同时改这里。
    let (parts, body) = request.into_parts();
    let bytes = match Bytes::from_request(Request::from_parts(parts.clone(), body), &()).await {
        Ok(bytes) => bytes,
        Err(rejection) => return rejection.into_response(),
    };
    let request = Request::from_parts(parts, Body::from(bytes));
    let permit = match state.db_access.begin_write().await {
        Ok(permit) => permit,
        Err(status) => return read_only_response(&status),
    };
    let handler = tokio::spawn(async move {
        let response = next.run(request).await;
        drop(permit);
        response
    });
    match handler.await {
        Ok(response) => response,
        Err(error) => {
            tracing::error!(err = %error, "DbWrite handler task failed");
            StatusCode::INTERNAL_SERVER_ERROR.into_response()
        }
    }
}

#[cfg(test)]
#[path = "route_policy_tests.rs"]
mod tests;
