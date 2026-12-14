use crate::utils::error::AppError;
use rusqlite::Connection;
use std::path::PathBuf;
use std::sync::{Mutex, MutexGuard};
use std::time::Duration;
use tracing::{error, info, warn};

/// 单条迁移定义
struct Migration {
    version: i64,
    description: &'static str,
    up_sql: &'static str,
}

/// 版本化迁移列表（仅追加，不可修改已有项）
///
/// V1 = 初始表结构（projects + launch_history + todos + todo_subtasks）
/// V2 = launch_history 添加 claude_session_id / last_prompt / workspace_name / workspace_path / launch_cwd
/// V3 = todos 添加 my_day / my_day_date / reminder_at / recurrence
/// V4 = todos 添加 todo_type
/// V9 = launch_history/session_restore 统一 resume session 字段和运行环境
/// V10 = launch_history 添加 pty_session_id
/// V11 = launch_history 添加 wsl_distro
/// V12 = workspace snapshot identity on launch/restore records
/// V14 = LaunchProfile identity on launch/restore records
/// V15 = Provider selection mode on launch/restore records
/// V16 = task_bindings plan collaboration leader/worker fields
/// V17 = plans + plan_recall_dedup (plan-as-memory with recall stats)
/// V18 = usage_stats + usage_scan_state
/// V19 = usage_stats per-source-path schema
/// V20 = runner registry (runner_profiles + runner_instances + port_claims)
/// V21 = launch_history 添加 resume_source（resume id 来源：issued/osc-title/backfill/rescue/manual）
/// V22 = layout_snapshots shared desktop/Web pane layout state
/// V23 = 洗掉 launch_history 里被 CLI hook 回填污染的 `\\?\` 路径（数据迁移，非 schema）
/// V24 = Claude/Codex 本地会话索引与增量扫描状态
/// V29 = launch_history 清理重复 launch id 并增加 project_id 唯一索引
/// V45 = session_index.title（CLI 自带标题）+ session_learned_roots（hook 学到的转录根目录）
/// V47 = todos 添加 issue_url / issue_number（GitHub Issue 导入去重）
/// V48 = workflows / workflow_stages / workflow_tasks（多阶段持久工作流，docs/114）
/// V49 = mesh_peers（Bot 组网对端地址候选，docs/112 §5）
/// V50 = usage 活跃度：usage_stats.turn_count + usage_model_stats + usage_sessions
/// V51 = workflow_tasks.claim_generation / claimed_at / receipt_binding_id（claim 世代 CAS、陈旧判定、持久回执，docs/121 3.1b）
/// V52 = workbench_tasks / workbench_task_sessions / workbench_task_events / workbench_digests（工作台，docs/118）
/// V53 = orchestration_leases（编排宿主租约与 fencing epoch，docs/123 §5.2 / S1）
/// V54 = workflow_tasks.launch_epoch / launch_started_at（在途启动 fencing，docs/123 §5.6 / S4）
const MIGRATIONS: &[Migration] = &[
    Migration {
        version: 1,
        description: "initial tables: projects, launch_history, todos, todo_subtasks",
        up_sql: "
            CREATE TABLE IF NOT EXISTS projects (
                id TEXT PRIMARY KEY,
                name TEXT NOT NULL,
                path TEXT NOT NULL UNIQUE,
                created_at TEXT NOT NULL,
                alias TEXT
            );

            CREATE TABLE IF NOT EXISTS launch_history (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                project_id TEXT NOT NULL,
                project_name TEXT NOT NULL,
                project_path TEXT NOT NULL,
                launched_at TEXT NOT NULL
            );

            CREATE TABLE IF NOT EXISTS todos (
                id TEXT PRIMARY KEY,
                title TEXT NOT NULL,
                description TEXT DEFAULT '',
                status TEXT NOT NULL DEFAULT 'todo',
                priority TEXT NOT NULL DEFAULT 'medium',
                scope TEXT NOT NULL DEFAULT 'global',
                scope_ref TEXT,
                tags TEXT DEFAULT '[]',
                due_date TEXT,
                sort_order INTEGER NOT NULL DEFAULT 0,
                created_at TEXT NOT NULL,
                updated_at TEXT NOT NULL
            );

            CREATE TABLE IF NOT EXISTS todo_subtasks (
                id TEXT PRIMARY KEY,
                todo_id TEXT NOT NULL,
                title TEXT NOT NULL,
                completed INTEGER NOT NULL DEFAULT 0,
                sort_order INTEGER NOT NULL DEFAULT 0,
                created_at TEXT NOT NULL,
                FOREIGN KEY (todo_id) REFERENCES todos(id) ON DELETE CASCADE
            );
        ",
    },
    Migration {
        version: 2,
        description: "launch_history: add claude_session_id, last_prompt, workspace_name, workspace_path, launch_cwd",
        up_sql: "
            ALTER TABLE launch_history ADD COLUMN claude_session_id TEXT;
            ALTER TABLE launch_history ADD COLUMN last_prompt TEXT;
            ALTER TABLE launch_history ADD COLUMN workspace_name TEXT;
            ALTER TABLE launch_history ADD COLUMN workspace_path TEXT;
            ALTER TABLE launch_history ADD COLUMN launch_cwd TEXT;
        ",
    },
    Migration {
        version: 3,
        description: "todos: add my_day, my_day_date, reminder_at, recurrence",
        up_sql: "
            ALTER TABLE todos ADD COLUMN my_day INTEGER DEFAULT 0;
            ALTER TABLE todos ADD COLUMN my_day_date TEXT;
            ALTER TABLE todos ADD COLUMN reminder_at TEXT;
            ALTER TABLE todos ADD COLUMN recurrence TEXT;
        ",
    },
    Migration {
        version: 4,
        description: "todos: add todo_type",
        up_sql: "
            ALTER TABLE todos ADD COLUMN todo_type TEXT DEFAULT '';
        ",
    },
    Migration {
        version: 5,
        description: "specs: create specs table",
        up_sql: "
            CREATE TABLE IF NOT EXISTS specs (
                id TEXT PRIMARY KEY,
                project_path TEXT NOT NULL,
                title TEXT NOT NULL,
                file_name TEXT NOT NULL,
                status TEXT NOT NULL DEFAULT 'draft',
                todo_id TEXT,
                created_at TEXT NOT NULL,
                updated_at TEXT NOT NULL,
                archived_at TEXT
            );
            CREATE INDEX IF NOT EXISTS idx_specs_project_path ON specs(project_path);
            CREATE INDEX IF NOT EXISTS idx_specs_status ON specs(project_path, status);
        ",
    },
    Migration {
        version: 6,
        description: "launch_history: add provider_id",
        up_sql: "
            ALTER TABLE launch_history ADD COLUMN provider_id TEXT;
        ",
    },
    Migration {
        version: 7,
        description: "terminal_sessions: session restore support",
        up_sql: "
            CREATE TABLE IF NOT EXISTS terminal_sessions (
                session_id TEXT PRIMARY KEY,
                tab_id TEXT NOT NULL,
                pane_id TEXT NOT NULL,
                project_path TEXT NOT NULL,
                workspace_name TEXT,
                workspace_path TEXT,
                provider_id TEXT,
                cli_tool TEXT NOT NULL DEFAULT 'none',
                resume_id TEXT,
                claude_session_id TEXT,
                ssh_config TEXT,
                custom_title TEXT,
                created_at TEXT NOT NULL,
                saved_at TEXT NOT NULL
            );
        ",
    },
    Migration {
        version: 8,
        description: "task_bindings: orchestration task binding support",
        up_sql: "
            CREATE TABLE IF NOT EXISTS task_bindings (
                id TEXT PRIMARY KEY,
                title TEXT NOT NULL,
                prompt TEXT,
                session_id TEXT,
                todo_id TEXT,
                project_path TEXT NOT NULL,
                workspace_name TEXT,
                cli_tool TEXT NOT NULL DEFAULT 'claude',
                status TEXT NOT NULL DEFAULT 'pending',
                progress INTEGER NOT NULL DEFAULT 0,
                completion_summary TEXT,
                exit_code INTEGER,
                sort_order INTEGER NOT NULL DEFAULT 0,
                created_at TEXT NOT NULL,
                updated_at TEXT NOT NULL
            );
            CREATE INDEX IF NOT EXISTS idx_task_bindings_status ON task_bindings(status);
            CREATE INDEX IF NOT EXISTS idx_task_bindings_project ON task_bindings(project_path);
            CREATE INDEX IF NOT EXISTS idx_task_bindings_session ON task_bindings(session_id);
        ",
    },
    Migration {
        version: 9,
        description: "launch_history/terminal_sessions: add unified resume session fields",
        up_sql: "
            ALTER TABLE launch_history ADD COLUMN resume_session_id TEXT;
            ALTER TABLE launch_history ADD COLUMN cli_tool TEXT NOT NULL DEFAULT 'none';
            ALTER TABLE launch_history ADD COLUMN runtime_kind TEXT NOT NULL DEFAULT 'local';

            UPDATE launch_history
            SET resume_session_id = claude_session_id
            WHERE resume_session_id IS NULL AND claude_session_id IS NOT NULL;

            UPDATE launch_history
            SET cli_tool = 'claude'
            WHERE resume_session_id IS NOT NULL AND (cli_tool IS NULL OR cli_tool = '' OR cli_tool = 'none');

            ALTER TABLE terminal_sessions ADD COLUMN runtime_kind TEXT NOT NULL DEFAULT 'local';
        ",
    },
    Migration {
        version: 10,
        description: "launch_history: add pty_session_id",
        up_sql: "
            ALTER TABLE launch_history ADD COLUMN pty_session_id TEXT;
        ",
    },
    Migration {
        version: 11,
        description: "launch_history: add wsl_distro",
        up_sql: "
            ALTER TABLE launch_history ADD COLUMN wsl_distro TEXT;
        ",
    },
    Migration {
        version: 12,
        description: "workspace state identity on launch/restore records",
        up_sql: "
            ALTER TABLE launch_history ADD COLUMN workspace_session_id TEXT;
            ALTER TABLE terminal_sessions ADD COLUMN workspace_session_id TEXT;
            CREATE INDEX IF NOT EXISTS idx_launch_history_workspace_session
                ON launch_history(workspace_session_id);
            CREATE INDEX IF NOT EXISTS idx_terminal_sessions_workspace_session
                ON terminal_sessions(workspace_session_id);
        ",
    },
    Migration {
        version: 13,
        description: "rename workspace session identity to workspace snapshot identity",
        up_sql: "
            ALTER TABLE launch_history ADD COLUMN workspace_snapshot_id TEXT;
            ALTER TABLE terminal_sessions ADD COLUMN workspace_snapshot_id TEXT;
            UPDATE launch_history
            SET workspace_snapshot_id = workspace_session_id
            WHERE workspace_snapshot_id IS NULL AND workspace_session_id IS NOT NULL;
            UPDATE terminal_sessions
            SET workspace_snapshot_id = workspace_session_id
            WHERE workspace_snapshot_id IS NULL AND workspace_session_id IS NOT NULL;
            CREATE INDEX IF NOT EXISTS idx_launch_history_workspace_snapshot
                ON launch_history(workspace_snapshot_id);
            CREATE INDEX IF NOT EXISTS idx_terminal_sessions_workspace_snapshot
                ON terminal_sessions(workspace_snapshot_id);
        ",
    },
    Migration {
        version: 14,
        description: "launch profile identity on launch/restore records",
        up_sql: "
            ALTER TABLE launch_history ADD COLUMN launch_profile_id TEXT;
            ALTER TABLE terminal_sessions ADD COLUMN launch_profile_id TEXT;
            CREATE INDEX IF NOT EXISTS idx_launch_history_launch_profile
                ON launch_history(launch_profile_id);
            CREATE INDEX IF NOT EXISTS idx_terminal_sessions_launch_profile
                ON terminal_sessions(launch_profile_id);
        ",
    },
    Migration {
        version: 15,
        description: "launch/restore records: add provider selection mode",
        up_sql: "
            ALTER TABLE launch_history ADD COLUMN provider_selection TEXT;
            ALTER TABLE terminal_sessions ADD COLUMN provider_selection TEXT;
        ",
    },
    Migration {
        version: 16,
        description: "task_bindings: add plan collaboration leader/worker fields",
        up_sql: "
            ALTER TABLE task_bindings ADD COLUMN role TEXT NOT NULL DEFAULT 'task';
            ALTER TABLE task_bindings ADD COLUMN parent_id TEXT;
            ALTER TABLE task_bindings ADD COLUMN plan_path TEXT;
            ALTER TABLE task_bindings ADD COLUMN normalized_plan_path TEXT;
            ALTER TABLE task_bindings ADD COLUMN pane_id TEXT;
            ALTER TABLE task_bindings ADD COLUMN tab_id TEXT;
            ALTER TABLE task_bindings ADD COLUMN resume_id TEXT;
            ALTER TABLE task_bindings ADD COLUMN metadata TEXT;

            CREATE INDEX IF NOT EXISTS idx_task_bindings_role ON task_bindings(role);
            CREATE INDEX IF NOT EXISTS idx_task_bindings_parent ON task_bindings(parent_id);
            CREATE INDEX IF NOT EXISTS idx_task_bindings_plan_path ON task_bindings(normalized_plan_path);
            CREATE INDEX IF NOT EXISTS idx_task_bindings_resume ON task_bindings(resume_id);
            CREATE INDEX IF NOT EXISTS idx_task_bindings_pane ON task_bindings(pane_id);
        ",
    },
    Migration {
        version: 17,
        description: "plans: plan-as-memory table with workspace/project scope and recall stats",
        up_sql: "
            CREATE TABLE IF NOT EXISTS plans (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                task_binding_id TEXT REFERENCES task_bindings(id) ON DELETE SET NULL,
                workspace_name TEXT,
                project_path TEXT NOT NULL,
                session_id TEXT,
                plan_path TEXT NOT NULL,
                archived_path TEXT NOT NULL,
                intent TEXT,
                tags_json TEXT,
                scope_json TEXT,
                risk TEXT,
                followups TEXT,
                recall_count INTEGER NOT NULL DEFAULT 0,
                last_recalled_at INTEGER,
                archived INTEGER NOT NULL DEFAULT 0,
                created_at INTEGER NOT NULL,
                UNIQUE(archived_path)
            );

            CREATE INDEX IF NOT EXISTS idx_plans_workspace_created ON plans(workspace_name, created_at DESC);
            CREATE INDEX IF NOT EXISTS idx_plans_project_created ON plans(project_path, created_at DESC);
            CREATE INDEX IF NOT EXISTS idx_plans_recall ON plans(recall_count DESC, created_at DESC);
            CREATE INDEX IF NOT EXISTS idx_plans_session ON plans(session_id);

            CREATE TABLE IF NOT EXISTS plan_recall_dedup (
                session_id TEXT NOT NULL,
                plan_id INTEGER NOT NULL REFERENCES plans(id) ON DELETE CASCADE,
                first_recalled_at INTEGER NOT NULL,
                PRIMARY KEY (session_id, plan_id)
            );
        ",
    },
    Migration {
        version: 18,
        description: "usage stats daily aggregates and jsonl scan state",
        up_sql: "
            CREATE TABLE IF NOT EXISTS usage_stats (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                date TEXT NOT NULL,
                cli_tool TEXT NOT NULL,
                workspace_name TEXT NOT NULL,
                char_count INTEGER NOT NULL DEFAULT 0,
                token_input INTEGER NOT NULL DEFAULT 0,
                token_output INTEGER NOT NULL DEFAULT 0,
                token_cache_read INTEGER NOT NULL DEFAULT 0,
                token_cache_creation INTEGER NOT NULL DEFAULT 0,
                updated_at TEXT NOT NULL,
                UNIQUE(date, cli_tool, workspace_name)
            );
            CREATE INDEX IF NOT EXISTS idx_usage_stats_date ON usage_stats(date);
            CREATE INDEX IF NOT EXISTS idx_usage_stats_workspace_date
                ON usage_stats(workspace_name, date);

            CREATE TABLE IF NOT EXISTS usage_scan_state (
                jsonl_path TEXT PRIMARY KEY,
                last_byte_offset INTEGER NOT NULL,
                last_mtime_ms INTEGER NOT NULL,
                scanned_at TEXT NOT NULL
            );
        ",
    },
    Migration {
        version: 19,
        description: "usage_stats: per-source-path schema (idempotent jsonl rescan)",
        up_sql: "
            DROP TABLE IF EXISTS usage_stats;
            CREATE TABLE usage_stats (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                date TEXT NOT NULL,
                cli_tool TEXT NOT NULL,
                workspace_name TEXT NOT NULL,
                source_path TEXT NOT NULL,
                char_count INTEGER NOT NULL DEFAULT 0,
                token_input INTEGER NOT NULL DEFAULT 0,
                token_output INTEGER NOT NULL DEFAULT 0,
                token_cache_read INTEGER NOT NULL DEFAULT 0,
                token_cache_creation INTEGER NOT NULL DEFAULT 0,
                updated_at TEXT NOT NULL,
                UNIQUE(date, cli_tool, workspace_name, source_path)
            );
            CREATE INDEX idx_usage_stats_date ON usage_stats(date);
            CREATE INDEX idx_usage_stats_workspace_date
                ON usage_stats(workspace_name, date);

            -- 清空 scan_state 触发所有 jsonl 重扫一次；新表 INSERT OR REPLACE 幂等，不会重复累加
            DELETE FROM usage_scan_state;
        ",
    },
    Migration {
        version: 20,
        description: "runner registry: profiles + instances + port_claims",
        up_sql: "
            CREATE TABLE IF NOT EXISTS runner_profiles (
                id TEXT PRIMARY KEY,
                project_path TEXT NOT NULL,
                workspace_name TEXT,
                name TEXT NOT NULL,
                command TEXT NOT NULL,
                cwd TEXT NOT NULL,
                runtime_kind TEXT NOT NULL,
                wsl_distro TEXT,
                ssh_machine_id TEXT,
                env_json TEXT,
                expected_ports_json TEXT,
                tool_hint TEXT,
                last_started_at TEXT,
                created_at TEXT NOT NULL,
                updated_at TEXT NOT NULL,
                UNIQUE(project_path, name)
            );

            CREATE TABLE IF NOT EXISTS runner_instances (
                id TEXT PRIMARY KEY,
                profile_id TEXT,
                project_path TEXT NOT NULL,
                workspace_name TEXT,
                session_id TEXT,
                root_pid INTEGER NOT NULL,
                runtime_kind TEXT NOT NULL,
                command TEXT NOT NULL,
                cwd TEXT NOT NULL,
                started_at TEXT NOT NULL,
                exited_at TEXT,
                exit_code INTEGER,
                status TEXT NOT NULL DEFAULT 'running',
                metadata TEXT
            );

            CREATE TABLE IF NOT EXISTS port_claims (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                instance_id TEXT REFERENCES runner_instances(id) ON DELETE CASCADE,
                pid INTEGER NOT NULL,
                port INTEGER NOT NULL,
                protocol TEXT NOT NULL,
                listen_addr TEXT,
                detected_at TEXT NOT NULL,
                UNIQUE(pid, port, protocol)
            );

            CREATE INDEX IF NOT EXISTS idx_runner_profiles_project
                ON runner_profiles(project_path);
            CREATE INDEX IF NOT EXISTS idx_runner_profiles_last_started
                ON runner_profiles(project_path, last_started_at DESC);
            CREATE INDEX IF NOT EXISTS idx_runner_instances_project
                ON runner_instances(project_path);
            CREATE INDEX IF NOT EXISTS idx_runner_instances_status
                ON runner_instances(status);
            CREATE INDEX IF NOT EXISTS idx_runner_instances_session
                ON runner_instances(session_id);
            CREATE INDEX IF NOT EXISTS idx_port_claims_port
                ON port_claims(port);
            CREATE INDEX IF NOT EXISTS idx_port_claims_instance
                ON port_claims(instance_id);
        ",
    },
    Migration {
        version: 21,
        description: "launch_history: add resume_source (issued/osc-title/backfill/rescue/manual)",
        up_sql: "
            ALTER TABLE launch_history ADD COLUMN resume_source TEXT;
        ",
    },
    Migration {
        version: 22,
        description: "layout_snapshots: shared desktop/web pane layout state",
        up_sql: "
            CREATE TABLE IF NOT EXISTS layout_snapshots (
                profile_id TEXT PRIMARY KEY,
                workspace_id TEXT,
                workspace_name TEXT,
                payload_json TEXT NOT NULL,
                saved_at TEXT NOT NULL,
                source TEXT NOT NULL
            );
            CREATE INDEX IF NOT EXISTS idx_layout_snapshots_workspace
                ON layout_snapshots(workspace_id);
        ",
    },
    Migration {
        version: 23,
        description: "launch_history: strip \\\\?\\ verbatim prefix from launch_cwd/workspace_path",
        // 存量数据清洗（见 docs/35-unc-path-contamination.md）：CLI hook 的
        // `canonicalize()` 把 `\\?\C:\...` 回填进 launch_cwd，再经前端回流成 PTY cwd，
        // 被 cmd.exe 拒绝并静默回落 C:\Windows。
        //
        // 这条迁移会改用户真实数据，因此严格限定：
        //   * 只对**恰好**以 `\\?\` 开头的值做 substr(…, 5)，其余一字不动；
        //   * 排除 `\\?\UNC\`——它无法靠裸剥前缀降级成合法路径（与 dunce 语义一致）；
        //   * 天然幂等：剥完就不再匹配 WHERE，重复执行是 no-op。
        up_sql: "
            UPDATE launch_history
               SET launch_cwd = substr(launch_cwd, 5)
             WHERE launch_cwd IS NOT NULL
               AND substr(launch_cwd, 1, 4) = '\\\\?\\'
               AND substr(launch_cwd, 1, 8) <> '\\\\?\\UNC\\';

            UPDATE launch_history
               SET workspace_path = substr(workspace_path, 5)
             WHERE workspace_path IS NOT NULL
               AND substr(workspace_path, 1, 4) = '\\\\?\\'
               AND substr(workspace_path, 1, 8) <> '\\\\?\\UNC\\';
        ",
    },
    Migration {
        version: 24,
        description: "session index cache and incremental scan state",
        up_sql: "
            CREATE TABLE IF NOT EXISTS session_index (
                session_id TEXT PRIMARY KEY,
                cli_tool TEXT NOT NULL,
                file_path TEXT NOT NULL,
                cwd TEXT NOT NULL,
                project_path_norm TEXT NOT NULL,
                project_name TEXT NOT NULL,
                workspace_name TEXT,
                first_prompt TEXT NOT NULL DEFAULT '',
                last_summary TEXT NOT NULL DEFAULT '',
                message_count INTEGER NOT NULL DEFAULT 0,
                mtime_ms INTEGER NOT NULL,
                size INTEGER NOT NULL,
                source TEXT NOT NULL,
                wsl_distro TEXT,
                updated_at TEXT NOT NULL
            );
            CREATE INDEX IF NOT EXISTS idx_session_index_cli_tool
                ON session_index(cli_tool);
            CREATE INDEX IF NOT EXISTS idx_session_index_project_path
                ON session_index(project_path_norm);
            CREATE INDEX IF NOT EXISTS idx_session_index_mtime
                ON session_index(mtime_ms DESC);
            CREATE INDEX IF NOT EXISTS idx_session_index_workspace
                ON session_index(workspace_name);

            CREATE TABLE IF NOT EXISTS session_scan_state (
                file_path TEXT PRIMARY KEY,
                mtime_ms INTEGER NOT NULL,
                size INTEGER NOT NULL,
                scanned_at TEXT NOT NULL
            );
        ",
    },
    Migration {
        version: 25,
        description: "ai panel history: workspace-scoped persistence with claimable ownership",
        up_sql: "
            CREATE TABLE IF NOT EXISTS ai_panels (
                panel_id TEXT PRIMARY KEY,
                workspace_name TEXT,
                project_path TEXT,
                title TEXT NOT NULL,
                format TEXT NOT NULL,
                content TEXT NOT NULL,
                driver_name TEXT NOT NULL,
                owner_session_id TEXT,
                created_at TEXT NOT NULL,
                updated_at TEXT NOT NULL
            );

            CREATE INDEX IF NOT EXISTS idx_ai_panels_workspace_updated
                ON ai_panels(workspace_name, updated_at DESC);
            CREATE INDEX IF NOT EXISTS idx_ai_panels_updated
                ON ai_panels(updated_at DESC);
            CREATE INDEX IF NOT EXISTS idx_ai_panels_owner
                ON ai_panels(owner_session_id);
        ",
    },
    Migration {
        version: 26,
        description: "terminal_sessions: per-leaf anchor + complete runtime fingerprint",
        // 只增列，旧版本可忽略新数据（docs/61 阶段 1）。
        // terminal_pane_id/layout_id：终端 tab 可含多个分屏 leaf，只存 tab_id 会把 PTY
        // 挂到错误的分屏格子。wsl_config/machine_name：缺 WSL distro/remotePath 时，
        // 接管后的重建会落到本地错误目录。
        up_sql: "
            ALTER TABLE terminal_sessions ADD COLUMN terminal_pane_id TEXT;
            ALTER TABLE terminal_sessions ADD COLUMN layout_id TEXT;
            ALTER TABLE terminal_sessions ADD COLUMN wsl_config TEXT;
            ALTER TABLE terminal_sessions ADD COLUMN machine_name TEXT;

            CREATE INDEX IF NOT EXISTS idx_terminal_sessions_anchor
                ON terminal_sessions(layout_id, tab_id, terminal_pane_id);
        ",
    },
    Migration {
        version: 27,
        description: "terminal session immutable provenance and observation ownership",
        // Additive only. `terminal_sessions` remains the mutable layout observation table;
        // daemon birth evidence is immutable and kept separately so periodic saves cannot rewrite
        // the facts used by startup adoption.
        up_sql: "
            ALTER TABLE terminal_sessions ADD COLUMN observer_instance_id TEXT;

            CREATE TABLE IF NOT EXISTS terminal_session_provenance (
                session_id TEXT PRIMARY KEY,
                daemon_generation INTEGER NOT NULL,
                birth_nonce TEXT NOT NULL,
                origin_instance_id TEXT,
                origin_layout_id TEXT,
                origin_tab_id TEXT,
                origin_terminal_pane_id TEXT,
                project_path TEXT NOT NULL,
                runtime_kind TEXT NOT NULL,
                cli_tool TEXT NOT NULL,
                resume_id TEXT,
                created_at_ms INTEGER NOT NULL
            );

            CREATE INDEX IF NOT EXISTS idx_terminal_session_provenance_generation
                ON terminal_session_provenance(daemon_generation, created_at_ms);
        ",
    },
    Migration {
        version: 28,
        description: "repair v26/v27 schema drift left by batch-level duplicate-column tolerance",
        // 修复而非新功能。
        //
        // 旧迁移器把整条迁移交给 execute_batch，再对 "duplicate column name" 整体容错。
        // execute_batch 在首条语句报错就停止，于是「首条 ALTER 撞上已存在的列」会被当成
        // 「整条迁移已应用」吞掉——后续的建表/加列/建索引一条都没跑，版本号却照记。
        // 结果是库停在残缺 schema 且迁移永不重跑（实测：terminal_session_provenance
        // 只有 9 列，缺三个锚点列，用户点「启动终端」时才炸）。
        //
        // 本迁移把 v26/v27 的产物全部重新声明一遍。全部语句都是幂等的
        // （IF NOT EXISTS / ADD COLUMN 撞车由新的按语句容错跳过），
        // 对 schema 完好的库是无害空转。
        up_sql: "
            ALTER TABLE terminal_sessions ADD COLUMN terminal_pane_id TEXT;
            ALTER TABLE terminal_sessions ADD COLUMN layout_id TEXT;
            ALTER TABLE terminal_sessions ADD COLUMN wsl_config TEXT;
            ALTER TABLE terminal_sessions ADD COLUMN machine_name TEXT;
            ALTER TABLE terminal_sessions ADD COLUMN observer_instance_id TEXT;

            CREATE TABLE IF NOT EXISTS terminal_session_provenance (
                session_id TEXT PRIMARY KEY,
                daemon_generation INTEGER NOT NULL,
                birth_nonce TEXT NOT NULL,
                origin_instance_id TEXT,
                origin_layout_id TEXT,
                origin_tab_id TEXT,
                origin_terminal_pane_id TEXT,
                project_path TEXT NOT NULL,
                runtime_kind TEXT NOT NULL,
                cli_tool TEXT NOT NULL,
                resume_id TEXT,
                created_at_ms INTEGER NOT NULL
            );

            ALTER TABLE terminal_session_provenance ADD COLUMN origin_layout_id TEXT;
            ALTER TABLE terminal_session_provenance ADD COLUMN origin_tab_id TEXT;
            ALTER TABLE terminal_session_provenance ADD COLUMN origin_terminal_pane_id TEXT;

            CREATE INDEX IF NOT EXISTS idx_terminal_sessions_anchor
                ON terminal_sessions(layout_id, tab_id, terminal_pane_id);

            CREATE INDEX IF NOT EXISTS idx_terminal_session_provenance_generation
                ON terminal_session_provenance(daemon_generation, created_at_ms);
        ",
    },
    Migration {
        version: 29,
        description: "launch_history: enforce one row per launch identity",
        // 历史库可能已经存在重复 project_id。确定性保留 launched_at 最新的一行，
        // 时间戳相同时保留 id 最大的一行；清理后再建立唯一索引。
        //
        // 极端残缺库可能已经把 schema_migrations 记到 v27，却没有 launch_history
        // （v28 的 provenance 修复测试复现了这种截断形态）。v29 不能因 DELETE
        // 引用缺表而阻断整个应用启动；这里补齐当前 launch_history schema，后续
        // 去重/索引语句仍保持可重入。
        up_sql: "
            CREATE TABLE IF NOT EXISTS launch_history (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                project_id TEXT NOT NULL,
                project_name TEXT NOT NULL,
                project_path TEXT NOT NULL,
                launched_at TEXT NOT NULL,
                claude_session_id TEXT,
                last_prompt TEXT,
                workspace_name TEXT,
                workspace_path TEXT,
                launch_cwd TEXT,
                provider_id TEXT,
                resume_session_id TEXT,
                cli_tool TEXT NOT NULL DEFAULT 'none',
                runtime_kind TEXT NOT NULL DEFAULT 'local',
                pty_session_id TEXT,
                wsl_distro TEXT,
                workspace_session_id TEXT,
                workspace_snapshot_id TEXT,
                launch_profile_id TEXT,
                provider_selection TEXT,
                resume_source TEXT
            );

            DELETE FROM launch_history
             WHERE id NOT IN (
                 SELECT candidate.id
                   FROM launch_history AS candidate
                  WHERE NOT EXISTS (
                      SELECT 1
                        FROM launch_history AS newer
                       WHERE newer.project_id = candidate.project_id
                         AND (
                             newer.launched_at > candidate.launched_at
                             OR (newer.launched_at = candidate.launched_at AND newer.id > candidate.id)
                         )
                  )
             );

            CREATE UNIQUE INDEX IF NOT EXISTS idx_launch_history_project_id_unique
                ON launch_history(project_id);
        ",
    },
    Migration {
        version: 30,
        description: "launch_history: add model_id",
        up_sql: "
            ALTER TABLE launch_history ADD COLUMN model_id TEXT;
        ",
    },
    Migration {
        version: 31,
        description: "todos: add activity timeline",
        up_sql: "
            CREATE TABLE IF NOT EXISTS todo_activities (
                id TEXT PRIMARY KEY,
                todo_id TEXT NOT NULL,
                action TEXT NOT NULL,
                detail TEXT,
                created_at TEXT NOT NULL,
                FOREIGN KEY (todo_id) REFERENCES todos(id) ON DELETE CASCADE
            );

            CREATE INDEX IF NOT EXISTS idx_todo_activities_todo_created
                ON todo_activities(todo_id, created_at DESC);
        ",
    },
    Migration {
        version: 32,
        description: "task_bindings: add worker_kind",
        up_sql: "
            ALTER TABLE task_bindings ADD COLUMN worker_kind TEXT;
        ",
    },
    Migration {
        version: 33,
        description: "mcp_tool_call_stats: per-tool call counters (docs/89 §5, 只计数不记内容)",
        up_sql: "
            CREATE TABLE IF NOT EXISTS mcp_tool_call_stats (
                tool_name TEXT PRIMARY KEY,
                call_count INTEGER NOT NULL,
                last_called_at TEXT NOT NULL
            );
        ",
    },
    Migration {
        version: 34,
        description: "persistent terminal task queues and dispatch claims",
        up_sql: "
            CREATE TABLE IF NOT EXISTS task_queue_runtime (
                id INTEGER PRIMARY KEY CHECK (id = 1),
                enabled INTEGER NOT NULL DEFAULT 1 CHECK (enabled IN (0, 1)),
                dispatch_generation INTEGER NOT NULL DEFAULT 0 CHECK (dispatch_generation >= 0),
                updated_at INTEGER NOT NULL
            );

            CREATE TABLE IF NOT EXISTS terminal_task_queues (
                session_id TEXT PRIMARY KEY NOT NULL,
                paused INTEGER NOT NULL DEFAULT 0 CHECK (paused IN (0, 1)),
                unattended INTEGER NOT NULL DEFAULT 0 CHECK (unattended IN (0, 1)),
                runtime_state TEXT NOT NULL DEFAULT 'running'
                    CHECK (runtime_state IN ('running', 'confirming_idle', 'dispatching', 'action_required', 'send_failed', 'session_ended')),
                reason TEXT,
                revision INTEGER NOT NULL DEFAULT 0 CHECK (revision >= 0),
                active_dispatch_token TEXT,
                dispatch_started_at INTEGER,
                created_at INTEGER NOT NULL,
                updated_at INTEGER NOT NULL,
                CHECK (
                    (active_dispatch_token IS NULL AND dispatch_started_at IS NULL)
                    OR (active_dispatch_token IS NOT NULL AND dispatch_started_at IS NOT NULL)
                )
            );

            CREATE TABLE IF NOT EXISTS terminal_task_queue_items (
                id TEXT PRIMARY KEY NOT NULL,
                session_id TEXT NOT NULL,
                position INTEGER NOT NULL CHECK (position >= 0),
                text TEXT NOT NULL,
                image_refs_json TEXT NOT NULL DEFAULT '[]',
                state TEXT NOT NULL DEFAULT 'queued'
                    CHECK (state IN ('queued', 'dispatching', 'failed', 'delivery_unknown')),
                dispatch_token TEXT,
                last_error_code TEXT,
                last_error_message TEXT,
                created_at INTEGER NOT NULL,
                updated_at INTEGER NOT NULL,
                FOREIGN KEY (session_id) REFERENCES terminal_task_queues(session_id) ON DELETE CASCADE,
                UNIQUE (session_id, position),
                UNIQUE (session_id, dispatch_token),
                CHECK (
                    (state = 'dispatching' AND dispatch_token IS NOT NULL)
                    OR (state != 'dispatching' AND dispatch_token IS NULL)
                )
            );

            CREATE TABLE IF NOT EXISTS terminal_task_queue_permission_decisions (
                session_id TEXT NOT NULL,
                tool_use_id TEXT NOT NULL,
                request_fingerprint TEXT NOT NULL,
                decision TEXT NOT NULL CHECK (decision IN ('allow')),
                created_at INTEGER NOT NULL,
                PRIMARY KEY (session_id, tool_use_id),
                FOREIGN KEY (session_id) REFERENCES terminal_task_queues(session_id) ON DELETE CASCADE
            );

            INSERT OR IGNORE INTO task_queue_runtime(id, enabled, dispatch_generation, updated_at)
            VALUES (1, 1, 0, CAST(strftime('%s','now') AS INTEGER) * 1000);

            CREATE INDEX IF NOT EXISTS idx_terminal_task_queue_items_session_state_position
                ON terminal_task_queue_items(session_id, state, position);
        ",
    },
    Migration {
        version: 35,
        description: "backfill birth anchors on provenance rows written without them",
        // 修复被 bug 写坏的数据，不是新功能。
        //
        // orchestrator 的几条创建路径过去硬写 `origin_*: None`——PTY 建在前端决定
        // 落点之前，当时确实拿不到锚点。后果是这些会话（清一色是 MCP 派发的 worker）
        // 在恢复期被身份核对拦下，且**永远补不回来**：`save_provenance` 是
        // ON CONFLICT DO NOTHING，而 backfill 只找整行缺失的，NULL 锚点行不算「缺失」。
        //
        // 新版本已在创建时预分配锚点（daemon 侧还有一层兜底），这里把存量补上。
        // 只在观测行确实存在时回填，绝不凭空造值；`WHERE ... IS NULL` 自限，幂等。
        //
        // 前置 DDL 不是新功能，是**补齐**：残缺库（schema_migrations 记到某个版本、
        // DDL 却没真跑，v28 正是为治这个而加）里这两张表可能根本不存在，而迁移器只对
        // "duplicate column name" 容错，缺表会直接中断整个应用启动。
        //
        // 必须把 v7 之后加过的列与索引**全部**声明一遍，不能只补本迁移自己要读的那
        // 一列：缺表时建出个残缺表，而 v26/v28 已被标记跑过、不会再补，等于把「迁移
        // 中断」换成后续读写时的 "no such column"，更难诊断。语句全部幂等，schema
        // 完好的库上是无害空转——与 v28/v29 同一套路。
        up_sql: "
            CREATE TABLE IF NOT EXISTS terminal_sessions (
                session_id TEXT PRIMARY KEY,
                tab_id TEXT NOT NULL,
                pane_id TEXT NOT NULL,
                project_path TEXT NOT NULL,
                workspace_name TEXT,
                workspace_path TEXT,
                provider_id TEXT,
                cli_tool TEXT NOT NULL DEFAULT 'none',
                resume_id TEXT,
                claude_session_id TEXT,
                ssh_config TEXT,
                custom_title TEXT,
                created_at TEXT NOT NULL,
                saved_at TEXT NOT NULL
            );

            ALTER TABLE terminal_sessions ADD COLUMN runtime_kind TEXT NOT NULL DEFAULT 'local';
            ALTER TABLE terminal_sessions ADD COLUMN workspace_session_id TEXT;
            ALTER TABLE terminal_sessions ADD COLUMN workspace_snapshot_id TEXT;
            ALTER TABLE terminal_sessions ADD COLUMN launch_profile_id TEXT;
            ALTER TABLE terminal_sessions ADD COLUMN provider_selection TEXT;
            ALTER TABLE terminal_sessions ADD COLUMN terminal_pane_id TEXT;
            ALTER TABLE terminal_sessions ADD COLUMN layout_id TEXT;
            ALTER TABLE terminal_sessions ADD COLUMN wsl_config TEXT;
            ALTER TABLE terminal_sessions ADD COLUMN machine_name TEXT;
            ALTER TABLE terminal_sessions ADD COLUMN observer_instance_id TEXT;

            CREATE INDEX IF NOT EXISTS idx_terminal_sessions_workspace_session
                ON terminal_sessions(workspace_session_id);
            CREATE INDEX IF NOT EXISTS idx_terminal_sessions_workspace_snapshot
                ON terminal_sessions(workspace_snapshot_id);
            CREATE INDEX IF NOT EXISTS idx_terminal_sessions_launch_profile
                ON terminal_sessions(launch_profile_id);
            CREATE INDEX IF NOT EXISTS idx_terminal_sessions_anchor
                ON terminal_sessions(layout_id, tab_id, terminal_pane_id);

            CREATE TABLE IF NOT EXISTS terminal_session_provenance (
                session_id TEXT PRIMARY KEY,
                daemon_generation INTEGER NOT NULL,
                birth_nonce TEXT NOT NULL,
                origin_instance_id TEXT,
                origin_layout_id TEXT,
                origin_tab_id TEXT,
                origin_terminal_pane_id TEXT,
                project_path TEXT NOT NULL,
                runtime_kind TEXT NOT NULL,
                cli_tool TEXT NOT NULL,
                resume_id TEXT,
                created_at_ms INTEGER NOT NULL
            );

            CREATE INDEX IF NOT EXISTS idx_terminal_session_provenance_generation
                ON terminal_session_provenance(daemon_generation, created_at_ms);

            UPDATE terminal_session_provenance AS p
               SET origin_tab_id = COALESCE(
                     p.origin_tab_id,
                     (SELECT ts.tab_id FROM terminal_sessions ts
                       WHERE ts.session_id = p.session_id)),
                   origin_terminal_pane_id = COALESCE(
                     p.origin_terminal_pane_id,
                     (SELECT ts.terminal_pane_id FROM terminal_sessions ts
                       WHERE ts.session_id = p.session_id))
             WHERE (p.origin_tab_id IS NULL OR p.origin_terminal_pane_id IS NULL)
               AND EXISTS (
                     SELECT 1 FROM terminal_sessions ts
                      WHERE ts.session_id = p.session_id
                        AND ts.tab_id IS NOT NULL
                        AND ts.terminal_pane_id IS NOT NULL);
        ",
    },
    Migration {
        version: 36,
        description: "media canvas nodes, runs, assets and data edges",
        up_sql: "
            CREATE TABLE IF NOT EXISTS media_nodes (
                id TEXT PRIMARY KEY NOT NULL,
                workspace_id TEXT NOT NULL,
                layout_id TEXT NOT NULL,
                kind TEXT NOT NULL CHECK (kind IN ('image', 'video')),
                title TEXT NOT NULL,
                default_operation TEXT NOT NULL,
                provider_id TEXT,
                model_id TEXT,
                parameters_json TEXT NOT NULL DEFAULT '{}',
                deleted_at TEXT,
                created_at TEXT NOT NULL,
                updated_at TEXT NOT NULL
            );

            CREATE INDEX IF NOT EXISTS idx_media_nodes_workspace_layout
                ON media_nodes(workspace_id, layout_id, deleted_at, updated_at DESC);

            CREATE TABLE IF NOT EXISTS media_runs (
                id TEXT PRIMARY KEY NOT NULL,
                node_id TEXT NOT NULL,
                operation TEXT NOT NULL,
                status TEXT NOT NULL DEFAULT 'queued'
                    CHECK (status IN ('queued', 'submitting', 'processing', 'downloading', 'canceling', 'succeeded', 'failed', 'canceled')),
                attempt INTEGER NOT NULL DEFAULT 1 CHECK (attempt > 0),
                client_request_id TEXT,
                provider_id TEXT,
                model_id TEXT,
                request_json TEXT NOT NULL DEFAULT '{}',
                remote_job_id TEXT,
                progress INTEGER CHECK (progress IS NULL OR (progress >= 0 AND progress <= 100)),
                error_code TEXT,
                error_message TEXT,
                lease_owner TEXT,
                lease_expires_at TEXT,
                created_at TEXT NOT NULL,
                updated_at TEXT NOT NULL,
                FOREIGN KEY (node_id) REFERENCES media_nodes(id) ON DELETE CASCADE,
                UNIQUE (node_id, client_request_id)
            );

            CREATE INDEX IF NOT EXISTS idx_media_runs_node_created
                ON media_runs(node_id, created_at DESC);
            CREATE INDEX IF NOT EXISTS idx_media_runs_status_updated
                ON media_runs(status, updated_at);
            CREATE INDEX IF NOT EXISTS idx_media_runs_provider_remote
                ON media_runs(provider_id, remote_job_id);
            CREATE UNIQUE INDEX IF NOT EXISTS idx_media_runs_client_request_id
                ON media_runs(client_request_id)
                WHERE client_request_id IS NOT NULL;

            CREATE TABLE IF NOT EXISTS media_assets (
                id TEXT PRIMARY KEY NOT NULL,
                workspace_id TEXT NOT NULL,
                run_id TEXT,
                relative_path TEXT NOT NULL,
                mime_type TEXT NOT NULL,
                size_bytes INTEGER NOT NULL CHECK (size_bytes >= 0),
                sha256 TEXT,
                width INTEGER CHECK (width IS NULL OR width >= 0),
                height INTEGER CHECK (height IS NULL OR height >= 0),
                duration_ms INTEGER CHECK (duration_ms IS NULL OR duration_ms >= 0),
                metadata_json TEXT NOT NULL DEFAULT '{}',
                created_at TEXT NOT NULL,
                FOREIGN KEY (run_id) REFERENCES media_runs(id) ON DELETE SET NULL,
                UNIQUE (workspace_id, relative_path)
            );

            CREATE INDEX IF NOT EXISTS idx_media_assets_workspace_created
                ON media_assets(workspace_id, created_at DESC);
            CREATE INDEX IF NOT EXISTS idx_media_assets_run
                ON media_assets(run_id, created_at);

            CREATE TABLE IF NOT EXISTS media_run_assets (
                run_id TEXT NOT NULL,
                asset_id TEXT NOT NULL,
                role TEXT NOT NULL CHECK (role IN ('input', 'output')),
                ordinal INTEGER NOT NULL DEFAULT 0 CHECK (ordinal >= 0),
                PRIMARY KEY (run_id, asset_id, role),
                FOREIGN KEY (run_id) REFERENCES media_runs(id) ON DELETE CASCADE,
                FOREIGN KEY (asset_id) REFERENCES media_assets(id) ON DELETE CASCADE
            );

            CREATE INDEX IF NOT EXISTS idx_media_run_assets_lookup
                ON media_run_assets(run_id, role, ordinal);

            CREATE TABLE IF NOT EXISTS media_edges (
                id TEXT PRIMARY KEY NOT NULL,
                workspace_id TEXT NOT NULL,
                layout_id TEXT NOT NULL,
                source_node_id TEXT NOT NULL,
                source_port TEXT NOT NULL,
                target_node_id TEXT NOT NULL,
                target_port TEXT NOT NULL,
                selector TEXT NOT NULL DEFAULT 'latest_succeeded'
                    CHECK (selector IN ('latest_succeeded', 'specific_asset')),
                asset_id TEXT,
                created_at TEXT NOT NULL,
                FOREIGN KEY (source_node_id) REFERENCES media_nodes(id) ON DELETE CASCADE,
                FOREIGN KEY (target_node_id) REFERENCES media_nodes(id) ON DELETE CASCADE,
                FOREIGN KEY (asset_id) REFERENCES media_assets(id) ON DELETE SET NULL,
                UNIQUE (source_node_id, source_port, target_node_id, target_port)
            );

            CREATE INDEX IF NOT EXISTS idx_media_edges_workspace_layout
                ON media_edges(workspace_id, layout_id, created_at);
             CREATE INDEX IF NOT EXISTS idx_media_edges_target
                ON media_edges(target_node_id, target_port);
        ",
    },
    Migration {
        version: 37,
        description: "media execution fingerprints, cache index and queue priority",
        up_sql: "
            ALTER TABLE media_runs ADD COLUMN execution_fingerprint TEXT;
            ALTER TABLE media_runs ADD COLUMN priority INTEGER NOT NULL DEFAULT 0;
            ALTER TABLE media_runs ADD COLUMN cache_hit INTEGER NOT NULL DEFAULT 0
                CHECK (cache_hit IN (0, 1));
            ALTER TABLE media_runs ADD COLUMN cache_policy TEXT NOT NULL DEFAULT 'read_write'
                CHECK (cache_policy IN ('read_write', 'bypass', 'refresh'));

            CREATE INDEX IF NOT EXISTS idx_media_runs_queue_priority
                ON media_runs(status, priority DESC, created_at ASC, id ASC);
            CREATE INDEX IF NOT EXISTS idx_media_runs_execution_fingerprint
                ON media_runs(execution_fingerprint, status, created_at DESC);

            CREATE TABLE IF NOT EXISTS media_cache_entries (
                workspace_id TEXT NOT NULL,
                execution_fingerprint TEXT NOT NULL,
                source_run_id TEXT NOT NULL,
                created_at TEXT NOT NULL,
                last_hit_at TEXT,
                hit_count INTEGER NOT NULL DEFAULT 0 CHECK (hit_count >= 0),
                PRIMARY KEY (workspace_id, execution_fingerprint),
                FOREIGN KEY (source_run_id) REFERENCES media_runs(id) ON DELETE CASCADE
            );

            CREATE INDEX IF NOT EXISTS idx_media_cache_source_run
                ON media_cache_entries(source_run_id);
        ",
    },
    Migration {
        version: 38,
        description: "short-drama pipeline: projects, episodes and shots",
        up_sql: "
            CREATE TABLE IF NOT EXISTS drama_projects (
                id TEXT PRIMARY KEY,
                workspace_id TEXT NOT NULL,
                title TEXT NOT NULL,
                description TEXT NOT NULL DEFAULT '',
                created_at TEXT NOT NULL,
                updated_at TEXT NOT NULL
            );
            CREATE INDEX IF NOT EXISTS idx_drama_projects_workspace
                ON drama_projects(workspace_id, updated_at DESC);

            CREATE TABLE IF NOT EXISTS drama_episodes (
                id TEXT PRIMARY KEY,
                drama_id TEXT NOT NULL,
                ordinal INTEGER NOT NULL DEFAULT 0,
                title TEXT NOT NULL,
                screenplay TEXT NOT NULL DEFAULT '',
                created_at TEXT NOT NULL,
                updated_at TEXT NOT NULL,
                FOREIGN KEY (drama_id) REFERENCES drama_projects(id) ON DELETE CASCADE
            );
            CREATE INDEX IF NOT EXISTS idx_drama_episodes_drama
                ON drama_episodes(drama_id, ordinal ASC, created_at ASC);

            CREATE TABLE IF NOT EXISTS drama_shots (
                id TEXT PRIMARY KEY,
                episode_id TEXT NOT NULL,
                ordinal INTEGER NOT NULL DEFAULT 0,
                title TEXT NOT NULL DEFAULT '',
                dialogue TEXT NOT NULL DEFAULT '',
                prompt TEXT NOT NULL DEFAULT '',
                image_node_id TEXT,
                image_run_id TEXT,
                video_node_id TEXT,
                video_run_id TEXT,
                created_at TEXT NOT NULL,
                updated_at TEXT NOT NULL,
                FOREIGN KEY (episode_id) REFERENCES drama_episodes(id) ON DELETE CASCADE
            );
            CREATE INDEX IF NOT EXISTS idx_drama_shots_episode
                ON drama_shots(episode_id, ordinal ASC, created_at ASC);
        ",
    },
    Migration {
        version: 39,
        description: "terminal observations retain independent launch cwd",
        up_sql: "
            ALTER TABLE terminal_sessions ADD COLUMN launch_cwd TEXT;
            UPDATE terminal_sessions SET launch_cwd = (
                SELECT lh.launch_cwd FROM launch_history lh
                WHERE lh.pty_session_id = terminal_sessions.session_id
                ORDER BY lh.launched_at DESC, lh.id DESC LIMIT 1
            ) WHERE launch_cwd IS NULL;
        ",
    },
    Migration {
        version: 40,
        description: "heavy_commands: heavy workload ledger (hook + sampler episodes)",
        up_sql: "
            CREATE TABLE IF NOT EXISTS heavy_commands (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                session_id TEXT NOT NULL,
                project_path TEXT NOT NULL DEFAULT '',
                workspace TEXT,
                cli_tool TEXT NOT NULL DEFAULT 'none',
                runtime_kind TEXT NOT NULL DEFAULT 'local',
                cmd_normalized TEXT NOT NULL,
                cmd_redacted TEXT NOT NULL,
                source TEXT NOT NULL DEFAULT 'hook',
                started_at INTEGER NOT NULL,
                ended_at INTEGER,
                duration_ms INTEGER,
                exit_code INTEGER,
                peak_cpu_pct REAL,
                peak_mem_bytes INTEGER,
                cpu_seconds REAL,
                target TEXT NOT NULL DEFAULT 'local',
                offloaded_reason TEXT,
                created_at INTEGER NOT NULL
            );
            CREATE INDEX IF NOT EXISTS idx_heavy_commands_started
                ON heavy_commands(started_at DESC);
            CREATE INDEX IF NOT EXISTS idx_heavy_commands_project_cmd
                ON heavy_commands(project_path, cmd_normalized, started_at DESC);
        ",
    },
    Migration {
        version: 41,
        description: "remove unsafe legacy command text while retaining workload metrics",
        up_sql: "UPDATE heavy_commands SET cmd_normalized = '(legacy command)', cmd_redacted = '[legacy command text removed for privacy]';",
    },
    // V42：启动失败状态（WSL 原生 CLI 缺失等「进程起了但 CLI 根本没跑」的情形）。
    // 此前这类启动与成功启动在表里无法区分，预发的 resume id 照样落库，重启恢复
    // 把它算作 resumed 并拿不存在的 id 去 `--resume`。两列均可空，旧二进制忽略即可。
    Migration {
        version: 42,
        description: "launch_history: launch_status + failure_reason for failed launches",
        up_sql: "
            ALTER TABLE launch_history ADD COLUMN launch_status TEXT;
            ALTER TABLE launch_history ADD COLUMN failure_reason TEXT;
        ",
    },
    Migration {
        version: 43,
        description: "task_bindings: stable report revision independent of metadata updates",
        up_sql: "ALTER TABLE task_bindings ADD COLUMN report_revision INTEGER NOT NULL DEFAULT 0 CHECK(report_revision >= 0);",
    },
    Migration {
        version: 44,
        description: "task completion criteria and explicit acceptance",
        up_sql: "CREATE TABLE IF NOT EXISTS task_completion (
            task_id TEXT PRIMARY KEY REFERENCES task_bindings(id) ON DELETE CASCADE,
            revision INTEGER NOT NULL DEFAULT 0,
            criteria_json TEXT NOT NULL DEFAULT '{\"definitionOfDone\":\"\",\"requiredCommands\":[]}',
            acceptance_json TEXT
        );",
    },
    Migration {
        version: 45,
        description: "session index: CLI-generated title + transcript roots learned from hooks",
        // 先补建表（与 v24 同结构，真实库里是 no-op）：只种了版本号的库没有这张表，ALTER 会失败。
        up_sql: "
            CREATE TABLE IF NOT EXISTS session_index (
                session_id TEXT PRIMARY KEY,
                cli_tool TEXT NOT NULL,
                file_path TEXT NOT NULL,
                cwd TEXT NOT NULL,
                project_path_norm TEXT NOT NULL,
                project_name TEXT NOT NULL,
                workspace_name TEXT,
                first_prompt TEXT NOT NULL DEFAULT '',
                last_summary TEXT NOT NULL DEFAULT '',
                message_count INTEGER NOT NULL DEFAULT 0,
                mtime_ms INTEGER NOT NULL,
                size INTEGER NOT NULL,
                source TEXT NOT NULL,
                wsl_distro TEXT,
                updated_at TEXT NOT NULL
            );
            ALTER TABLE session_index ADD COLUMN title TEXT NOT NULL DEFAULT '';
            CREATE TABLE IF NOT EXISTS session_learned_roots (
                path TEXT PRIMARY KEY,
                cli_tool TEXT NOT NULL,
                learned_at TEXT NOT NULL
            );
        ",
    },
    // V46：启动记录 / 会话恢复记住实际用的供应商账号。登录型账号各占一个 CLI 配置目录，
    // 恢复时换了账号就找不到那段对话。可空：旧行 = 当时没记，按供应商默认账号处理。
    Migration {
        version: 46,
        description: "launch/restore records: remember the provider account",
        up_sql: "
            ALTER TABLE launch_history ADD COLUMN provider_account_id TEXT;
            ALTER TABLE terminal_sessions ADD COLUMN provider_account_id TEXT;
        ",
    },
    // V47：从 GitHub Issue 导入 Todo（docs/1xx-github-delivery）。issue_url 是去重键，
    // 部分唯一索引只约束已关联 issue 的行，普通任务不受影响。
    Migration {
        version: 47,
        description: "todos: link imported GitHub issues (url + number)",
        // 先补建表（与 v1+v3+v4 同结构，真实库里是 no-op）：只种了版本号的库没有这张表，ALTER 会失败。
        up_sql: "
            CREATE TABLE IF NOT EXISTS todos (
                id TEXT PRIMARY KEY,
                title TEXT NOT NULL,
                description TEXT DEFAULT '',
                status TEXT NOT NULL DEFAULT 'todo',
                priority TEXT NOT NULL DEFAULT 'medium',
                scope TEXT NOT NULL DEFAULT 'global',
                scope_ref TEXT,
                tags TEXT DEFAULT '[]',
                due_date TEXT,
                sort_order INTEGER NOT NULL DEFAULT 0,
                created_at TEXT NOT NULL,
                updated_at TEXT NOT NULL,
                my_day INTEGER DEFAULT 0,
                my_day_date TEXT,
                reminder_at TEXT,
                recurrence TEXT,
                todo_type TEXT DEFAULT ''
            );
            ALTER TABLE todos ADD COLUMN issue_url TEXT;
            ALTER TABLE todos ADD COLUMN issue_number INTEGER;
            CREATE UNIQUE INDEX IF NOT EXISTS idx_todos_issue_url
                ON todos(issue_url) WHERE issue_url IS NOT NULL;
        ",
    },
    // V48：多阶段持久工作流（docs/114）。只存编排进度，子任务仍是普通 task_bindings。
    // workflow_tasks 主键 (workflow_id, stage_index, task_key) 就是派发幂等键。
    Migration {
        version: 48,
        description: "staged workflows: workflows + workflow_stages + workflow_tasks",
        up_sql: "
            CREATE TABLE IF NOT EXISTS workflows (
                id TEXT PRIMARY KEY,
                pools_json TEXT NOT NULL DEFAULT '{}',
                status TEXT NOT NULL,
                created_at TEXT NOT NULL,
                updated_at TEXT NOT NULL
            );
            CREATE INDEX IF NOT EXISTS idx_workflows_status ON workflows(status);
            CREATE TABLE IF NOT EXISTS workflow_stages (
                workflow_id TEXT NOT NULL,
                stage_index INTEGER NOT NULL,
                stage_key TEXT NOT NULL,
                title TEXT,
                requires_approval INTEGER NOT NULL DEFAULT 0,
                status TEXT NOT NULL,
                approved_at TEXT,
                approved_via TEXT,
                error TEXT,
                updated_at TEXT NOT NULL,
                PRIMARY KEY (workflow_id, stage_index),
                UNIQUE (workflow_id, stage_key)
            );
            CREATE TABLE IF NOT EXISTS workflow_tasks (
                workflow_id TEXT NOT NULL,
                stage_index INTEGER NOT NULL,
                task_key TEXT NOT NULL,
                spec_json TEXT NOT NULL,
                pool TEXT NOT NULL,
                status TEXT NOT NULL,
                binding_id TEXT,
                result_json TEXT,
                error TEXT,
                updated_at TEXT NOT NULL,
                PRIMARY KEY (workflow_id, stage_index, task_key)
            );
            CREATE INDEX IF NOT EXISTS idx_workflow_tasks_binding ON workflow_tasks(binding_id);
        ",
    },
    // V49：Bot 组网（docs/112 §5）——已配对对端的地址候选 / 实例 id / 最近在线。
    // 对端本体仍在 devices.json + keyring（DeviceService），这里按 device_id 挂附加信息。
    Migration {
        version: 49,
        description: "bot mesh: peer address candidates and last-seen",
        up_sql: "
            CREATE TABLE IF NOT EXISTS mesh_peers (
                device_id TEXT PRIMARY KEY,
                instance_id TEXT,
                hostname TEXT,
                addresses_json TEXT NOT NULL DEFAULT '[]',
                preferred_url TEXT,
                last_seen_at TEXT,
                last_error TEXT,
                updated_at TEXT NOT NULL
            );
            CREATE INDEX IF NOT EXISTS idx_mesh_peers_instance ON mesh_peers(instance_id);
        ",
    },
    // V50：首页活跃度面板。只加列 / 加表，旧数据保持可读；
    // 统计算法版本同步 +1，下一轮扫描全量回填三处数据。
    Migration {
        version: 50,
        description: "usage activity: turn counts, per-model tokens, session spans",
        up_sql: "
            -- 兜底：极旧库 / 迁移测试里可能没有 usage_stats，先按 V19 结构补建再加列。
            CREATE TABLE IF NOT EXISTS usage_stats (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                date TEXT NOT NULL,
                cli_tool TEXT NOT NULL,
                workspace_name TEXT NOT NULL,
                source_path TEXT NOT NULL,
                char_count INTEGER NOT NULL DEFAULT 0,
                token_input INTEGER NOT NULL DEFAULT 0,
                token_output INTEGER NOT NULL DEFAULT 0,
                token_cache_read INTEGER NOT NULL DEFAULT 0,
                token_cache_creation INTEGER NOT NULL DEFAULT 0,
                updated_at TEXT NOT NULL,
                UNIQUE(date, cli_tool, workspace_name, source_path)
            );
            ALTER TABLE usage_stats ADD COLUMN turn_count INTEGER NOT NULL DEFAULT 0;
            CREATE INDEX IF NOT EXISTS idx_usage_stats_source ON usage_stats(source_path);

            CREATE TABLE IF NOT EXISTS usage_model_stats (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                date TEXT NOT NULL,
                cli_tool TEXT NOT NULL,
                workspace_name TEXT NOT NULL,
                source_path TEXT NOT NULL,
                model TEXT NOT NULL,
                token_input INTEGER NOT NULL DEFAULT 0,
                token_output INTEGER NOT NULL DEFAULT 0,
                token_cache_read INTEGER NOT NULL DEFAULT 0,
                token_cache_creation INTEGER NOT NULL DEFAULT 0,
                updated_at TEXT NOT NULL,
                UNIQUE(date, cli_tool, workspace_name, source_path, model)
            );
            CREATE INDEX IF NOT EXISTS idx_usage_model_stats_date ON usage_model_stats(date);
            CREATE INDEX IF NOT EXISTS idx_usage_model_stats_source
                ON usage_model_stats(source_path);

            CREATE TABLE IF NOT EXISTS usage_sessions (
                source_path TEXT PRIMARY KEY,
                cli_tool TEXT NOT NULL,
                workspace_name TEXT NOT NULL,
                started_at_ms INTEGER NOT NULL,
                ended_at_ms INTEGER NOT NULL,
                end_date TEXT NOT NULL,
                turn_count INTEGER NOT NULL DEFAULT 0,
                updated_at TEXT NOT NULL
            );
            CREATE INDEX IF NOT EXISTS idx_usage_sessions_end_date ON usage_sessions(end_date);
        ",
    },
    // V51：workflow claim 世代（docs/121 3.1b）。claim_generation 每次 claim / 续期 +1，
    // 所有结算按它做 CAS；claimed_at 只用来判断陈旧；receipt_binding_id 在启动会话之前
    // 写下回执绑定，之后不再改，恢复先认它。只加列，旧代码照常读写；
    // 存量 claimed 行以 updated_at 作为 claimed_at（等同 3.1b 之前的取值）。
    Migration {
        version: 51,
        description: "workflow task claim generation, claimed_at and receipt binding",
        up_sql: "
            ALTER TABLE workflow_tasks ADD COLUMN claim_generation INTEGER NOT NULL DEFAULT 0;
            ALTER TABLE workflow_tasks ADD COLUMN claimed_at TEXT;
            ALTER TABLE workflow_tasks ADD COLUMN receipt_binding_id TEXT;
            UPDATE workflow_tasks SET claimed_at = updated_at
             WHERE status = 'claimed' AND claimed_at IS NULL;
        ",
    },
    Migration {
        version: 52,
        description: "workbench: tasks, task sessions (segments), timeline events, digests",
        up_sql: "
            CREATE TABLE IF NOT EXISTS workbench_tasks (
                id TEXT PRIMARY KEY,
                title TEXT NOT NULL,
                title_locked INTEGER NOT NULL DEFAULT 0,
                title_placeholder INTEGER NOT NULL DEFAULT 0,
                goal TEXT,
                project_path TEXT NOT NULL,
                workspace_name TEXT,
                lifecycle TEXT NOT NULL DEFAULT 'active',
                snooze_until TEXT,
                todo_id TEXT,
                parent_id TEXT,
                follows_id TEXT,
                split_json TEXT,
                origin TEXT NOT NULL DEFAULT 'auto',
                pending_cli TEXT,
                created_at TEXT NOT NULL,
                updated_at TEXT NOT NULL,
                last_touched_at TEXT NOT NULL,
                done_at TEXT
            );
            CREATE INDEX IF NOT EXISTS idx_workbench_tasks_lifecycle ON workbench_tasks(lifecycle);
            CREATE INDEX IF NOT EXISTS idx_workbench_tasks_parent ON workbench_tasks(parent_id);

            CREATE TABLE IF NOT EXISTS workbench_task_sessions (
                task_id TEXT NOT NULL,
                session_id TEXT NOT NULL,
                cli_tool TEXT NOT NULL,
                role TEXT NOT NULL DEFAULT 'main',
                binding_id TEXT,
                resume_id TEXT,
                transcript_path TEXT,
                joined_at TEXT NOT NULL,
                ended_at TEXT,
                exit_code INTEGER,
                last_seen_at TEXT,
                last_turn_end_at TEXT,
                needs_since TEXT,
                range_from INTEGER NOT NULL DEFAULT 0,
                range_to INTEGER,
                turns INTEGER NOT NULL DEFAULT 0,
                first_prompt TEXT,
                last_prompt TEXT,
                PRIMARY KEY (task_id, session_id, range_from)
            );
            CREATE INDEX IF NOT EXISTS idx_workbench_sessions_session
                ON workbench_task_sessions(session_id, range_to);

            CREATE TABLE IF NOT EXISTS workbench_task_events (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                task_id TEXT NOT NULL,
                at TEXT NOT NULL,
                kind TEXT NOT NULL,
                text TEXT NOT NULL DEFAULT '',
                by_source TEXT NOT NULL DEFAULT 'system',
                code TEXT,
                session_id TEXT
            );
            CREATE INDEX IF NOT EXISTS idx_workbench_events_task ON workbench_task_events(task_id, id);

            CREATE TABLE IF NOT EXISTS workbench_digests (
                task_id TEXT NOT NULL,
                session_id TEXT NOT NULL DEFAULT '',
                source TEXT NOT NULL,
                goal TEXT,
                done TEXT,
                stopped_at TEXT,
                needs_you TEXT,
                next_step TEXT,
                suggest_done INTEGER NOT NULL DEFAULT 0,
                generated_at TEXT NOT NULL,
                input_cursor TEXT NOT NULL DEFAULT '',
                PRIMARY KEY (task_id, session_id)
            );
        ",
    },
    // V53：编排租约（docs/123 §5.2，route B S1）。一张单行表：谁是编排宿主、心跳、
    // 每次易主 +1 的 epoch（fencing token）。docs/123 原写作 V52，V52 已被工作台占用，
    // 顺延为 V53。种子行无主、released_clean = 1（从未有持有者，没有在途工作）。
    // heartbeat_at 种成 1970 年，第一次申请即视为过期可取。只建表 / 插种子行，
    // 旧代码不读这张表；重放靠 IF NOT EXISTS 与 INSERT OR IGNORE，不改已有行。
    // S4 的 launch_epoch / launch_started_at 加在 workflow_tasks 上，另起 V54。
    Migration {
        version: 53,
        description: "orchestration lease (route B host lease and fencing epoch)",
        up_sql: "
            CREATE TABLE IF NOT EXISTS orchestration_leases (
                name TEXT PRIMARY KEY,
                owner_id TEXT,
                owner_kind TEXT,
                pid INTEGER,
                started_at INTEGER,
                heartbeat_at TEXT NOT NULL,
                epoch INTEGER NOT NULL DEFAULT 0,
                protocol INTEGER NOT NULL DEFAULT 0,
                released_clean INTEGER NOT NULL DEFAULT 0
            );
            INSERT OR IGNORE INTO orchestration_leases (name, heartbeat_at, released_clean)
                VALUES ('orchestration', '1970-01-01T00:00:00.000000Z', 1);
        ",
    },
    // V54：在途启动 fencing（docs/123 §5.6，route B S4）。bind_receipt 在写回执的同一条
    // CAS 里记下派发宿主的租约 epoch 与回执时间；Shared 恢复据此判断「回执无会话」是不是
    // 前任宿主还在建会话（等待）而不是已经死掉（判失败）。只加列，旧代码不读；
    // 不改 V53（已发布的迁移不重跑，见 docs/123 §8.2 S1 记录）。重放时 ALTER 被跳过。
    Migration {
        version: 54,
        description: "workflow task launch epoch and launch start time (in-flight launch fencing)",
        up_sql: "
            ALTER TABLE workflow_tasks ADD COLUMN launch_epoch INTEGER;
            ALTER TABLE workflow_tasks ADD COLUMN launch_started_at TEXT;
        ",
    },
];

#[path = "db_access.rs"]
mod access;
pub use access::{DbRead, DbStatement, DbWrite, FromDbAccess, TxOutcome};
#[path = "db_companion.rs"]
mod companion;
#[path = "db_follower.rs"]
mod follower;
#[cfg(test)]
pub(crate) use follower::fail_restore_once;
pub use follower::{
    daemon_follower_window, parse_drvfs_mounts, FollowerAccess, FollowerDatabase,
    FollowerOpenError, FollowerOptions, FollowerReader, FollowerStatus, FollowerTx,
    FollowerWriteError, HostPlatform, ReadOnlyReason, SchemaPosition, WhenOlder,
    DAEMON_FOLLOWER_MIN_SCHEMA_VERSION, LATEST_SCHEMA_VERSION,
};

/// 数据库连接管理
pub struct Database {
    conn: Mutex<Connection>,
    /// follower 打开时的窗口与当前权限（`Database::new` / 内存库为 `None`）。
    follower: Option<follower::FollowerState>,
}

impl Database {
    /// 创建新的数据库连接
    pub fn new(db_path: PathBuf) -> Result<Self, AppError> {
        // 确保目录存在
        if let Some(parent) = db_path.parent() {
            std::fs::create_dir_all(parent).map_err(|e| {
                error!(path = %parent.display(), err = %e, "Failed to create database directory");
                AppError::from(format!("Failed to create database directory: {}", e))
            })?;
        }

        let conn = Connection::open(&db_path).map_err(|e| {
            error!(path = %db_path.display(), err = %e, "Failed to open database");
            AppError::from(format!("Failed to open database: {}", e))
        })?;

        // WAL 模式：提升读写并发性能，减少写锁等待。
        // `journal_mode` pragma 会返回结果行，必须通过 query_row 读取。
        conn.query_row("PRAGMA journal_mode = WAL", [], |row| {
            row.get::<_, String>(0)
        })
        .map_err(|e| {
            error!(err = %e, "Failed to enable WAL mode");
            AppError::from(format!("Failed to enable WAL mode: {}", e))
        })?;
        conn.pragma_update(None, "synchronous", "NORMAL")
            .map_err(|e| {
                error!(err = %e, "Failed to set synchronous pragma");
                AppError::from(format!("Failed to set synchronous pragma: {}", e))
            })?;
        conn.busy_timeout(Duration::from_millis(5000))
            .map_err(|e| {
                error!(err = %e, "Failed to set busy timeout");
                AppError::from(format!("Failed to set busy timeout: {}", e))
            })?;
        conn.pragma_update(None, "foreign_keys", "ON")
            .map_err(|e| AppError::from(format!("Failed to enable foreign keys: {e}")))?;

        Self::run_migrations(&conn)?;

        Ok(Self {
            conn: Mutex::new(conn),
            follower: None,
        })
    }

    /// 降级到内存数据库（磁盘数据库失败时的 fallback）
    pub fn new_fallback() -> Result<Self, AppError> {
        let conn = Connection::open_in_memory().map_err(|e| {
            error!(err = %e, "Failed to create fallback in-memory database");
            AppError::from(format!(
                "Failed to create fallback in-memory database: {}",
                e
            ))
        })?;
        conn.pragma_update(None, "foreign_keys", "ON")
            .map_err(|e| AppError::from(format!("Failed to enable foreign keys: {e}")))?;
        Self::run_migrations(&conn)?;
        Ok(Self {
            conn: Mutex::new(conn),
            follower: None,
        })
    }
}

/// 取语句首行做日志标识，避免把整段 DDL 灌进日志。
fn statement_head(statement: &str) -> String {
    let head: String = statement
        .lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .unwrap_or("")
        .chars()
        .take(80)
        .collect();
    head
}

/// 把一批 DDL 按分号切成单条语句。
///
/// 只需处理迁移里实际出现的语法：单引号字符串（含 `''` 转义）、`--` 行注释、
/// `/* */` 块注释。迁移中没有触发器体，因此不需要处理 `BEGIN ... END` 内的分号。
fn split_sql_statements(sql: &str) -> Vec<String> {
    let mut statements = Vec::new();
    let mut current = String::new();
    let mut chars = sql.chars().peekable();
    let mut in_string = false;

    while let Some(ch) = chars.next() {
        if in_string {
            current.push(ch);
            if ch == '\'' {
                // '' 是字符串内的转义单引号，不结束字符串
                if chars.peek() == Some(&'\'') {
                    current.push(chars.next().unwrap_or('\''));
                } else {
                    in_string = false;
                }
            }
            continue;
        }
        match ch {
            '\'' => {
                in_string = true;
                current.push(ch);
            }
            '-' if chars.peek() == Some(&'-') => {
                // 行注释：丢弃到行尾
                for next in chars.by_ref() {
                    if next == '\n' {
                        current.push('\n');
                        break;
                    }
                }
            }
            '/' if chars.peek() == Some(&'*') => {
                chars.next();
                let mut prev = '\0';
                for next in chars.by_ref() {
                    if prev == '*' && next == '/' {
                        break;
                    }
                    prev = next;
                }
            }
            ';' => {
                if !current.trim().is_empty() {
                    statements.push(current.trim().to_string());
                }
                current.clear();
            }
            _ => current.push(ch),
        }
    }
    if !current.trim().is_empty() {
        statements.push(current.trim().to_string());
    }
    statements
}

impl Database {
    /// 执行版本化数据库迁移
    fn run_migrations(conn: &Connection) -> Result<(), AppError> {
        Self::run_migrations_to(conn, i64::MAX)
    }

    /// 只迁到 `target`（含）为止。生产只走 [`Self::run_migrations`]；测试用它造出
    /// 「真的停在旧版本」的库（表结构就是旧的），而不是最新结构改个版本号。
    fn run_migrations_to(conn: &Connection, target: i64) -> Result<(), AppError> {
        // 确保 schema_migrations 表存在
        conn.execute_batch(
            "CREATE TABLE IF NOT EXISTS schema_migrations (
                version INTEGER PRIMARY KEY,
                description TEXT NOT NULL,
                applied_at TEXT NOT NULL DEFAULT (datetime('now'))
            );"
        )
        .map_err(|e| {
            error!(table = "schema_migrations", err = %e, "Failed to create schema_migrations table");
            AppError::from(format!("Failed to create schema_migrations table: {}", e))
        })?;

        let current_version = Self::get_current_version(conn)?;
        let pending: Vec<&Migration> = MIGRATIONS
            .iter()
            .filter(|m| m.version > current_version && m.version <= target)
            .collect();

        if pending.is_empty() {
            info!(
                "Database schema is up to date (version {})",
                current_version
            );
            return Ok(());
        }

        info!(
            "Running {} pending migration(s) (current: v{}, target: v{})",
            pending.len(),
            current_version,
            pending.last().map(|m| m.version).unwrap_or(current_version),
        );

        for migration in pending {
            info!(
                "Applying migration v{}: {}",
                migration.version, migration.description
            );

            // 每条迁移在一个事务内执行，保证原子性
            let tx = conn.unchecked_transaction()
                .map_err(|e| {
                    error!(version = migration.version, err = %e, "Failed to begin transaction for migration");
                    AppError::from(format!("Failed to begin transaction for migration v{}: {}", migration.version, e))
                })?;

            // 逐条执行，不用 execute_batch。
            //
            // 原实现把整条迁移丢给 execute_batch，再对 "duplicate column name" 整体容错。
            // 但 execute_batch **在第一条语句报错时就停止**，于是「首条 ALTER 撞上已存在的列」
            // 会被当成「整条迁移早已应用」而吞掉——**后面的建表/建索引一条都没跑**，
            // 版本号却照记，迁移从此永久跳过，库里静默缺表缺列。
            // v26（4 条连续 ALTER + 索引）与 v27（ALTER 在最前 + 建表 + 索引）都踩得到，
            // 实测有 dev 库因此停在 9 列的 terminal_session_provenance（应为 12 列）。
            //
            // 改成按语句粒度：某条 ALTER 因列已存在而失败，只跳过**这一条**，后续照常执行。
            for statement in split_sql_statements(migration.up_sql) {
                if let Err(e) = tx.execute_batch(&statement) {
                    let err_msg = e.to_string();
                    // SQLite 的 ALTER TABLE ADD COLUMN 对已存在列报 "duplicate column name"
                    if err_msg.contains("duplicate column name") {
                        warn!(
                            version = migration.version,
                            statement = %statement_head(&statement),
                            "Column already exists, skipping this statement and continuing with the rest"
                        );
                        continue;
                    }
                    return Err(AppError::from(format!(
                        "Migration v{} failed on statement `{}`: {}",
                        migration.version,
                        statement_head(&statement),
                        e
                    )));
                }
            }

            tx.execute(
                "INSERT OR REPLACE INTO schema_migrations (version, description) VALUES (?1, ?2)",
                rusqlite::params![migration.version, migration.description],
            )
            .map_err(|e| {
                error!(table = "schema_migrations", version = migration.version, err = %e, "Failed to record migration");
                AppError::from(format!(
                    "Failed to record migration v{}: {}",
                    migration.version, e
                ))
            })?;

            tx.commit().map_err(|e| {
                error!(version = migration.version, err = %e, "Failed to commit migration");
                AppError::from(format!(
                    "Failed to commit migration v{}: {}",
                    migration.version, e
                ))
            })?;

            info!("Migration v{} applied successfully", migration.version);
        }

        Ok(())
    }

    /// 获取当前数据库版本号（0 表示全新数据库）
    fn get_current_version(conn: &Connection) -> Result<i64, AppError> {
        let version: i64 = conn
            .query_row(
                "SELECT COALESCE(MAX(version), 0) FROM schema_migrations",
                [],
                |row| row.get(0),
            )
            .map_err(|e| {
                error!(table = "schema_migrations", err = %e, "Failed to query schema version");
                AppError::from(format!("Failed to query schema version: {}", e))
            })?;
        Ok(version)
    }

    /// 创建内存数据库（用于测试）
    #[cfg(test)]
    pub fn new_in_memory() -> Result<Self, AppError> {
        Self::new_fallback()
    }

    /// 获取数据库连接的可变引用
    ///
    /// follower（[`Database::open_follower`]）一律返回 `DB_FOLLOWER_RAW_CONNECTION`：
    /// 裸连接能关掉 `query_only` 绕过窗口检查。follower 只能经 `follower_read` /
    /// `follower_write_tx` 访问。
    pub fn connection(&self) -> Result<MutexGuard<'_, Connection>, AppError> {
        if self.follower.is_some() {
            return Err(AppError::coded_with_params(
                "DB_FOLLOWER_RAW_CONNECTION",
                "follower databases do not hand out the raw connection; \
                 use follower_read / follower_write_tx"
                    .to_string(),
                std::collections::HashMap::new(),
            ));
        }
        self.conn.lock().map_err(|_| {
            error!("Database lock poisoned");
            AppError::from("Database lock poisoned")
        })
    }
}

#[cfg(test)]
mod tests {
    include!("task_binding_report_revision_migration_tests.rs");
    use super::*;

    #[test]
    fn test_fresh_database_migrates_to_latest() {
        let db = Database::new_in_memory().expect("should create in-memory db");
        let conn = db.connection().expect("should get connection");
        let version = Database::get_current_version(&conn).expect("should get version");
        assert_eq!(version, MIGRATIONS.last().unwrap().version);
    }

    fn columns_of(conn: &Connection, table: &str) -> Vec<String> {
        let mut stmt = conn
            .prepare(&format!("PRAGMA table_info({table})"))
            .expect("pragma should prepare");
        let rows = stmt
            .query_map([], |row| row.get::<_, String>(1))
            .expect("pragma should run");
        rows.map(|r| r.expect("column name")).collect()
    }

    /// 首条 ALTER 撞上已存在的列时，**后续语句必须照常执行**。
    /// 旧实现用 execute_batch + 整批容错，会在这里静默丢掉后面所有建表/加列/建索引。
    #[test]
    fn duplicate_column_only_skips_that_statement() {
        let conn = Connection::open_in_memory().expect("in-memory db");
        conn.execute_batch(
            "CREATE TABLE t (id INTEGER PRIMARY KEY, existing TEXT);
             CREATE TABLE schema_migrations (
                version INTEGER PRIMARY KEY,
                description TEXT NOT NULL,
                applied_at TEXT NOT NULL DEFAULT (datetime('now'))
             );",
        )
        .expect("seed schema");

        // 模拟一条迁移：首条 ALTER 必然撞车，后两条是真正要落地的东西
        let sql = "
            ALTER TABLE t ADD COLUMN existing TEXT;
            ALTER TABLE t ADD COLUMN added_after_duplicate TEXT;
            CREATE TABLE created_after_duplicate (id INTEGER PRIMARY KEY);
        ";
        for statement in split_sql_statements(sql) {
            if let Err(e) = conn.execute_batch(&statement) {
                assert!(
                    e.to_string().contains("duplicate column name"),
                    "only duplicate-column errors may be skipped, got: {e}"
                );
                continue;
            }
        }

        assert!(
            columns_of(&conn, "t").contains(&"added_after_duplicate".to_string()),
            "撞车语句之后的 ALTER 被吞掉了"
        );
        let created: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM sqlite_master WHERE type='table' AND name='created_after_duplicate'",
                [],
                |row| row.get(0),
            )
            .expect("count table");
        assert_eq!(created, 1, "撞车语句之后的 CREATE TABLE 被吞掉了");
    }

    /// v28 修复：schema 停在残缺 v27 形态的库，升级后必须补齐锚点列。
    #[test]
    fn migration_28_repairs_truncated_provenance_table() {
        let conn = Connection::open_in_memory().expect("in-memory db");
        // 复现事故现场：9 列的 provenance 表 + 版本号已记到 27
        conn.execute_batch(
            "CREATE TABLE schema_migrations (
                version INTEGER PRIMARY KEY,
                description TEXT NOT NULL,
                applied_at TEXT NOT NULL DEFAULT (datetime('now'))
             );
             CREATE TABLE terminal_sessions (session_id TEXT PRIMARY KEY, tab_id TEXT);
             -- v32 的 ALTER 需要 task_bindings 存在（真实库由更早迁移建出，fixture 补最小形态）
             CREATE TABLE task_bindings (id TEXT PRIMARY KEY);
             CREATE TABLE terminal_session_provenance (
                session_id TEXT PRIMARY KEY,
                daemon_generation INTEGER NOT NULL,
                birth_nonce TEXT NOT NULL,
                origin_instance_id TEXT,
                project_path TEXT NOT NULL,
                runtime_kind TEXT NOT NULL,
                cli_tool TEXT NOT NULL,
                resume_id TEXT,
                created_at_ms INTEGER NOT NULL
             );",
        )
        .expect("seed damaged schema");
        for version in 1..=27 {
            conn.execute(
                "INSERT INTO schema_migrations (version, description) VALUES (?1, 'seeded')",
                rusqlite::params![version],
            )
            .expect("seed version");
        }
        assert_eq!(columns_of(&conn, "terminal_session_provenance").len(), 9);

        Database::run_migrations(&conn).expect("repair migration should apply");

        let cols = columns_of(&conn, "terminal_session_provenance");
        for expected in [
            "origin_layout_id",
            "origin_tab_id",
            "origin_terminal_pane_id",
        ] {
            assert!(cols.contains(&expected.to_string()), "缺列 {expected}");
        }
        assert_eq!(
            Database::get_current_version(&conn).expect("version"),
            MIGRATIONS.last().unwrap().version
        );
    }

    /// 整库 schema 快照：表/列/索引全量，用于比对两遍迁移的结果是否逐字节一致。
    fn schema_snapshot(conn: &Connection) -> Vec<String> {
        let mut stmt = conn
            .prepare(
                "SELECT type, name, COALESCE(sql, '') FROM sqlite_master
                  WHERE name NOT LIKE 'sqlite_%' ORDER BY type, name",
            )
            .expect("prepare schema query");
        let mut rows: Vec<String> = stmt
            .query_map([], |row| {
                Ok(format!(
                    "{}|{}|{}",
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, String>(2)?
                ))
            })
            .expect("query schema")
            .map(|row| row.expect("schema row"))
            .collect();
        rows.sort();
        rows
    }

    /// 幂等加强：跑两遍后 schema 必须逐条相同，且第二遍走 up-to-date 短路
    /// （版本数不增、不重复记录）。原用例只断言「第二遍不报错」——一条把
    /// 所有表重建成空表的迁移也能满足它。
    #[test]
    fn migrations_run_twice_produce_an_identical_schema_and_take_the_up_to_date_path() {
        let db = Database::new_in_memory().expect("first init");
        let conn = db.connection().expect("connection");

        let first = schema_snapshot(&conn);
        let version_after_first = Database::get_current_version(&conn).expect("version");
        let recorded_after_first: i64 = conn
            .query_row("SELECT COUNT(*) FROM schema_migrations", [], |row| {
                row.get(0)
            })
            .expect("count");

        Database::run_migrations(&conn).expect("second run");

        assert_eq!(schema_snapshot(&conn), first, "第二遍迁移改动了 schema");
        assert_eq!(
            Database::get_current_version(&conn).expect("version"),
            version_after_first
        );
        let recorded_after_second: i64 = conn
            .query_row("SELECT COUNT(*) FROM schema_migrations", [], |row| {
                row.get(0)
            })
            .expect("count");
        assert_eq!(
            recorded_after_second, recorded_after_first,
            "up-to-date 分支不该再写 schema_migrations"
        );
        assert_eq!(recorded_after_second, MIGRATIONS.len() as i64);
    }

    /// 半途失败必须整条回滚：已执行的语句不留痕、版本号不记、重跑仍 pending。
    ///
    /// 反面是最坏的一种库损坏——「版本号记了、DDL 只跑了一半」，迁移从此
    /// 永久跳过，库静默缺表缺列（v26/v27 就是这么坏的，见 v28 修复迁移）。
    /// 这里复刻 `run_migrations` 的单条迁移事务体，注入一条中途必失败的迁移。
    #[test]
    fn failed_migration_rolls_back_and_stays_pending() {
        let conn = Connection::open_in_memory().expect("in-memory db");
        conn.execute_batch(
            "CREATE TABLE schema_migrations (
                version INTEGER PRIMARY KEY,
                description TEXT NOT NULL,
                applied_at TEXT NOT NULL DEFAULT (datetime('now'))
             );",
        )
        .expect("seed schema_migrations");

        // 第 1 条成功建表，第 2 条引用不存在的表必然失败。
        let failing_sql = "
            CREATE TABLE half_applied (id INTEGER PRIMARY KEY);
            ALTER TABLE table_that_does_not_exist ADD COLUMN x TEXT;
        ";
        let version = 9_999_i64;

        let apply = |conn: &Connection| -> Result<(), AppError> {
            let tx = conn.unchecked_transaction().expect("begin tx");
            for statement in split_sql_statements(failing_sql) {
                if let Err(e) = tx.execute_batch(&statement) {
                    if e.to_string().contains("duplicate column name") {
                        continue;
                    }
                    return Err(AppError::from(format!(
                        "Migration v{version} failed on statement `{}`: {e}",
                        statement_head(&statement)
                    )));
                }
            }
            tx.execute(
                "INSERT OR REPLACE INTO schema_migrations (version, description) VALUES (?1, ?2)",
                rusqlite::params![version, "injected failure"],
            )
            .expect("record version");
            tx.commit().expect("commit");
            Ok(())
        };

        let error = apply(&conn).expect_err("injected migration must fail");
        assert!(error.to_string().contains("table_that_does_not_exist"));

        // ① 版本号没记
        let recorded: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM schema_migrations WHERE version = ?1",
                rusqlite::params![version],
                |row| row.get(0),
            )
            .expect("count version");
        assert_eq!(recorded, 0, "失败的迁移不得写进 schema_migrations");
        assert_eq!(
            Database::get_current_version(&conn).expect("version"),
            0,
            "失败迁移不得推高当前版本"
        );

        // ② 已执行的语句被回滚
        let created: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM sqlite_master WHERE type='table' AND name='half_applied'",
                [],
                |row| row.get(0),
            )
            .expect("count table");
        assert_eq!(
            created, 0,
            "失败前建的表必须随事务回滚，否则库停在半应用形态"
        );

        // ③ 重跑仍是 pending（同样失败，且现场依旧干净）——不会被当成「已应用」跳过
        let again = apply(&conn).expect_err("still pending, so it fails again");
        assert!(again.to_string().contains("table_that_does_not_exist"));
        assert_eq!(Database::get_current_version(&conn).expect("version"), 0);
    }

    #[test]
    fn migration_29_deduplicates_launch_ids_before_enforcing_uniqueness() {
        let conn = Connection::open_in_memory().expect("in-memory db");
        conn.execute_batch(
            "CREATE TABLE schema_migrations (
                version INTEGER PRIMARY KEY,
                description TEXT NOT NULL,
                applied_at TEXT NOT NULL DEFAULT (datetime('now'))
             );
             CREATE TABLE launch_history (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                project_id TEXT NOT NULL,
                launched_at TEXT NOT NULL,
                pty_session_id TEXT,
                launch_cwd TEXT
             );
             CREATE TABLE task_bindings (id TEXT PRIMARY KEY);
             INSERT INTO launch_history (project_id, launched_at) VALUES
                ('duplicate', '2026-01-01T00:00:00Z'),
                ('duplicate', '2026-01-02T00:00:00Z'),
                ('same-time', '2026-01-03T00:00:00Z'),
                ('same-time', '2026-01-03T00:00:00Z');",
        )
        .expect("seed duplicate launch ids");
        for version in 1..=28 {
            conn.execute(
                "INSERT INTO schema_migrations (version, description) VALUES (?1, 'seeded')",
                rusqlite::params![version],
            )
            .expect("seed version");
        }

        Database::run_migrations(&conn).expect("v29 migration");

        let rows: i64 = conn
            .query_row("SELECT COUNT(*) FROM launch_history", [], |row| row.get(0))
            .expect("count rows");
        assert_eq!(rows, 2);
        let kept_same_time_id: i64 = conn
            .query_row(
                "SELECT id FROM launch_history WHERE project_id = 'same-time'",
                [],
                |row| row.get(0),
            )
            .expect("kept same-time row");
        assert_eq!(kept_same_time_id, 4, "timestamp ties keep the largest id");
        assert!(conn
            .execute(
                "INSERT INTO launch_history (project_id, launched_at) VALUES ('duplicate', '2026-01-04')",
                [],
            )
            .is_err());
    }

    #[test]
    fn migration_39_preserves_v38_observations_and_backfills_only_matching_cwd() {
        let db = Database::new_in_memory().unwrap();
        let conn = db.connection().unwrap();
        conn.execute_batch("ALTER TABLE terminal_sessions DROP COLUMN launch_cwd;
            DELETE FROM schema_migrations WHERE version >= 39;
            INSERT INTO terminal_sessions (session_id, tab_id, pane_id, project_path, created_at, saved_at)
            VALUES ('legacy-pty', 'tab', 'pane', '/repo', '2026', '2026');
            INSERT INTO launch_history (project_id, project_name, project_path, launched_at, pty_session_id, launch_cwd)
            VALUES ('launch', 'repo', '/repo', '2026', 'legacy-pty', '/worktree');").unwrap();
        Database::run_migrations(&conn).unwrap();
        let read = || {
            conn.query_row("SELECT project_path, launch_cwd FROM terminal_sessions WHERE session_id = 'legacy-pty'", [],
            |row| Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))).unwrap()
        };
        assert_eq!(read(), ("/repo".into(), "/worktree".into()));
        Database::run_migrations(&conn).unwrap();
        assert_eq!(read(), ("/repo".into(), "/worktree".into()));
    }

    #[test]
    fn migration_30_preserves_v29_rows_with_a_null_model_id() {
        let conn = Connection::open_in_memory().expect("in-memory db");
        conn.execute_batch(
            "CREATE TABLE schema_migrations (
                version INTEGER PRIMARY KEY,
                description TEXT NOT NULL,
                applied_at TEXT NOT NULL DEFAULT (datetime('now'))
             );
             INSERT INTO schema_migrations (version, description) VALUES (29, 'seeded v29');
             CREATE TABLE launch_history (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                project_id TEXT NOT NULL,
                project_name TEXT NOT NULL,
                project_path TEXT NOT NULL,
                launched_at TEXT NOT NULL,
                provider_id TEXT,
                pty_session_id TEXT,
                launch_cwd TEXT
             );
             CREATE TABLE task_bindings (id TEXT PRIMARY KEY);
             INSERT INTO launch_history (
                project_id, project_name, project_path, launched_at, provider_id
             ) VALUES ('legacy-launch', 'Legacy', '/legacy', '2026-01-01', 'provider-a');",
        )
        .expect("seed v29 database");

        Database::run_migrations(&conn).expect("v30 migration");

        let (project_id, model_id): (String, Option<String>) = conn
            .query_row(
                "SELECT project_id, model_id FROM launch_history WHERE project_id = 'legacy-launch'",
                [],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .expect("read migrated row");
        assert_eq!(project_id, "legacy-launch");
        assert_eq!(model_id, None);
        Database::run_migrations(&conn).expect("v30 migration remains idempotent");
    }

    /// v35 治存量：orchestrator 过去硬写 `origin_*: None`，那些会话被身份核对拦下且
    /// 永远补不回来（凭证 ON CONFLICT DO NOTHING，backfill 只找整行缺失）。
    #[test]
    fn migration_35_backfills_birth_anchors_from_the_observation_row() {
        let db = Database::new_in_memory().expect("in-memory db");
        let conn = db.connection().expect("connection");
        conn.execute_batch(
            "INSERT INTO terminal_sessions (
                session_id, tab_id, pane_id, project_path, cli_tool,
                created_at, saved_at, terminal_pane_id, layout_id
             ) VALUES
                ('dispatched', 'tab-1', 'pane-1', '/repo', 'claude', '', '', 'leaf-1', 'layout-1'),
                ('observed-elsewhere', 'tab-2', 'pane-2', '/repo', 'claude', '', '', NULL, NULL);

             INSERT INTO terminal_session_provenance (
                session_id, daemon_generation, birth_nonce, project_path,
                runtime_kind, cli_tool, created_at_ms
             ) VALUES
                ('dispatched', 1, 'nonce-1', '/repo', 'local', 'claude', 1),
                ('observed-elsewhere', 1, 'nonce-2', '/repo', 'local', 'claude', 1),
                ('no-observation', 1, 'nonce-3', '/repo', 'local', 'claude', 1);",
        )
        .expect("seed rows written before the fix");
        // new_in_memory 已跑到最新版；把版本退回去让 v35 重跑这批种子数据。
        conn.execute("DELETE FROM schema_migrations WHERE version >= 35", [])
            .expect("rewind to pre-v35");

        Database::run_migrations(&conn).expect("v35 migration");

        let anchors = |session_id: &str| -> (Option<String>, Option<String>) {
            conn.query_row(
                "SELECT origin_tab_id, origin_terminal_pane_id
                   FROM terminal_session_provenance WHERE session_id = ?1",
                rusqlite::params![session_id],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .expect("read provenance")
        };

        assert_eq!(
            anchors("dispatched"),
            (Some("tab-1".to_string()), Some("leaf-1".to_string())),
            "观测行锚点齐全时应回填"
        );
        // 只在观测行确实带锚点时回填，绝不凭空造值——造出来的假锚点会让身份核对
        // 形同虚设，比继续拦着更糟。
        assert_eq!(
            anchors("observed-elsewhere"),
            (None, None),
            "观测行没有 terminal_pane_id 时不得回填"
        );
        assert_eq!(
            anchors("no-observation"),
            (None, None),
            "没有观测行时不得回填"
        );

        Database::run_migrations(&conn).expect("v35 remains idempotent");
    }

    #[test]
    fn migration_41_removes_legacy_credentials_but_keeps_metrics() {
        let db = Database::new_in_memory().unwrap();
        let conn = db.connection().unwrap();
        // 回放从 v41 起的全部迁移（v42 的 ALTER 撞上已存在列时按语句跳过）。
        conn.execute("DELETE FROM schema_migrations WHERE version >= 41", [])
            .unwrap();
        conn.execute("INSERT INTO heavy_commands (session_id,cmd_normalized,cmd_redacted,started_at,created_at,duration_ms) VALUES ('s','export token=SECRET','password=*** secret suffix',1,1,42)", []).unwrap();
        Database::run_migrations(&conn).unwrap();
        let (key, display, duration): (String, String, i64) = conn
            .query_row(
                "SELECT cmd_normalized,cmd_redacted,duration_ms FROM heavy_commands",
                [],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )
            .unwrap();
        assert_eq!(key, "(legacy command)");
        assert_eq!(display, "[legacy command text removed for privacy]");
        assert_eq!(duration, 42);
    }

    #[test]
    fn migration_versions_are_unique_and_strictly_increasing() {
        for pair in MIGRATIONS.windows(2) {
            assert!(
                pair[0].version < pair[1].version,
                "migration v{} must come before v{}",
                pair[0].version,
                pair[1].version
            );
        }
    }

    #[test]
    fn migration_42_adds_launch_failure_columns_after_v41_privacy_cleanup() {
        let db = Database::new_in_memory().unwrap();
        let conn = db.connection().unwrap();
        // 回到 v40：撤掉 v41/v42 的版本记录与 v42 新增的列，模拟已发布版本的库。
        conn.execute("DELETE FROM schema_migrations WHERE version >= 41", [])
            .unwrap();
        conn.execute_batch(
            "ALTER TABLE launch_history DROP COLUMN launch_status;
             ALTER TABLE launch_history DROP COLUMN failure_reason;",
        )
        .unwrap();
        conn.execute("INSERT INTO heavy_commands (session_id,cmd_normalized,cmd_redacted,started_at,created_at,duration_ms) VALUES ('s','export token=SECRET','token=***',1,1,7)", []).unwrap();
        Database::run_migrations(&conn).unwrap();

        let display: String = conn
            .query_row("SELECT cmd_redacted FROM heavy_commands", [], |row| {
                row.get(0)
            })
            .unwrap();
        assert_eq!(display, "[legacy command text removed for privacy]");
        let columns: Vec<String> = conn
            .prepare("SELECT name FROM pragma_table_info('launch_history')")
            .unwrap()
            .query_map([], |row| row.get(0))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap();
        assert!(columns.iter().any(|c| c == "launch_status"));
        assert!(columns.iter().any(|c| c == "failure_reason"));
        let applied: Vec<i64> = conn
            .prepare("SELECT version FROM schema_migrations WHERE version >= 41 ORDER BY version")
            .unwrap()
            .query_map([], |row| row.get(0))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap();
        assert_eq!(
            applied,
            [41, 42, 43, 44, 45, 46, 47, 48, 49, 50, 51, 52, 53, 54]
        );
    }

    #[test]
    fn migration_46_adds_a_null_provider_account_to_existing_rows() {
        let db = Database::new_in_memory().unwrap();
        let conn = db.connection().unwrap();
        // 回到 v45：撤掉 v46 的版本记录和它加的两列，模拟已发布版本的库。
        conn.execute("DELETE FROM schema_migrations WHERE version >= 46", [])
            .unwrap();
        conn.execute_batch(
            "ALTER TABLE launch_history DROP COLUMN provider_account_id;
             ALTER TABLE terminal_sessions DROP COLUMN provider_account_id;
             INSERT INTO launch_history (
                project_id, project_name, project_path, launched_at, provider_id
             ) VALUES ('legacy-launch', 'Legacy', '/legacy', '2026-01-01', 'provider-a');
             INSERT INTO terminal_sessions (
                session_id, tab_id, pane_id, project_path, provider_id, created_at, saved_at
             ) VALUES ('legacy-session', 'tab', 'pane', '/legacy', 'provider-a', '2026-01-01', '2026-01-01');",
        )
        .unwrap();

        Database::run_migrations(&conn).expect("v46 migration");

        for (table, key, id) in [
            ("launch_history", "project_id", "legacy-launch"),
            ("terminal_sessions", "session_id", "legacy-session"),
        ] {
            let (provider_id, account_id): (Option<String>, Option<String>) = conn
                .query_row(
                    &format!(
                        "SELECT provider_id, provider_account_id FROM {table} WHERE {key} = ?1"
                    ),
                    [id],
                    |row| Ok((row.get(0)?, row.get(1)?)),
                )
                .expect("read migrated row");
            assert_eq!(provider_id.as_deref(), Some("provider-a"), "{table}");
            assert_eq!(account_id, None, "{table}");
        }
        assert_eq!(
            Database::get_current_version(&conn).unwrap(),
            MIGRATIONS.last().unwrap().version
        );
        Database::run_migrations(&conn).expect("v46 migration remains idempotent");
    }

    #[test]
    fn migration_47_links_issues_and_keeps_existing_todos() {
        let db = Database::new_in_memory().unwrap();
        let conn = db.connection().unwrap();
        // 回到 v46：撤掉 v47 的记录、索引和列，模拟已发布版本的库。
        conn.execute("DELETE FROM schema_migrations WHERE version >= 47", [])
            .unwrap();
        conn.execute_batch(
            "DROP INDEX idx_todos_issue_url;
             ALTER TABLE todos DROP COLUMN issue_url;
             ALTER TABLE todos DROP COLUMN issue_number;
             INSERT INTO todos (id, title, status, priority, scope, tags, sort_order, created_at, updated_at)
             VALUES ('legacy', 'Legacy', 'todo', 'medium', 'global', '[]', 0, '2026-01-01', '2026-01-01');",
        )
        .unwrap();

        Database::run_migrations(&conn).expect("v47 migration");

        let (url, number): (Option<String>, Option<i64>) = conn
            .query_row(
                "SELECT issue_url, issue_number FROM todos WHERE id = 'legacy'",
                [],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .unwrap();
        assert_eq!((url, number), (None, None));
        let insert = "INSERT INTO todos (id, title, status, priority, scope, tags, sort_order, created_at, updated_at, issue_url)
             VALUES (?1, 't', 'todo', 'medium', 'project', '[]', 0, 'x', 'x', 'https://github.com/o/r/issues/1')";
        conn.execute(insert, ["a"]).unwrap();
        assert!(
            conn.execute(insert, ["b"]).is_err(),
            "issue_url must be unique"
        );
        Database::run_migrations(&conn).expect("v47 migration remains idempotent");
    }

    /// V51 adds the claim columns to a V50 database, backfills claimed_at for rows
    /// already claimed, and replays safely over its own columns.
    #[test]
    fn migration_v51_adds_claim_generation_and_backfills_claimed_at() {
        let db = Database::new_in_memory().unwrap();
        let conn = db.connection().unwrap();
        // Rebuild workflow tables as V48 created them, i.e. a V50 database.
        conn.execute_batch(
            "DROP TABLE workflow_tasks; DROP TABLE workflow_stages; DROP TABLE workflows;
             DELETE FROM schema_migrations WHERE version >= 51;",
        )
        .unwrap();
        let v48 = MIGRATIONS.iter().find(|m| m.version == 48).unwrap();
        conn.execute_batch(v48.up_sql).unwrap();
        conn.execute_batch(
            "INSERT INTO workflow_tasks (workflow_id, stage_index, task_key, spec_json, pool,
                status, updated_at)
             VALUES ('wf', 0, 'claimed', '{}', 'claude', 'claimed', '2026-01-01T00:00:00+00:00'),
                    ('wf', 0, 'pending', '{}', 'claude', 'pending', '2026-01-02T00:00:00+00:00');",
        )
        .unwrap();

        type Row = (i64, Option<String>, Option<String>);
        let read = |key: &str| -> Row {
            conn.query_row(
                "SELECT claim_generation, claimed_at, receipt_binding_id FROM workflow_tasks
                 WHERE task_key = ?1",
                [key],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )
            .unwrap()
        };
        Database::run_migrations(&conn).unwrap();
        assert_eq!(
            Database::get_current_version(&conn).unwrap(),
            MIGRATIONS.last().unwrap().version
        );
        assert_eq!(
            read("claimed"),
            (0, Some("2026-01-01T00:00:00+00:00".to_string()), None)
        );
        assert_eq!(read("pending"), (0, None, None));

        // Values written after V51 survive a replay over its own columns (each
        // ALTER is skipped; the backfill only fills a missing claimed_at).
        conn.execute(
            "UPDATE workflow_tasks SET claim_generation = 7,
                claimed_at = '2026-03-03T03:03:03+00:00', receipt_binding_id = 'child'
             WHERE task_key = 'claimed'",
            [],
        )
        .unwrap();
        conn.execute("DELETE FROM schema_migrations WHERE version = 51", [])
            .unwrap();
        Database::run_migrations(&conn).unwrap();
        assert_eq!(
            Database::get_current_version(&conn).unwrap(),
            MIGRATIONS.last().unwrap().version
        );
        assert_eq!(
            read("claimed"),
            (
                7,
                Some("2026-03-03T03:03:03+00:00".to_string()),
                Some("child".to_string())
            )
        );
        assert_eq!(read("pending"), (0, None, None));
    }

    #[test]
    fn migration_42_tolerates_columns_from_prerelease_launch_branch() {
        // fix/wsl-launch 的预发布构建曾把这两列记作 v41；这类库再跑 v42 时
        // ALTER 会撞上已存在列，必须按语句跳过而不是让启动失败。
        let db = Database::new_in_memory().unwrap();
        let conn = db.connection().unwrap();
        conn.execute("DELETE FROM schema_migrations WHERE version = 42", [])
            .unwrap();
        Database::run_migrations(&conn).expect("v42 must tolerate pre-existing columns");
        assert_eq!(
            Database::get_current_version(&conn).unwrap(),
            MIGRATIONS.last().unwrap().version
        );
    }

    #[test]
    fn test_all_tables_exist_after_migration() {
        let db = Database::new_in_memory().expect("should create db");
        let conn = db.connection().expect("should get connection");

        let tables = [
            "projects",
            "launch_history",
            "todos",
            "todo_subtasks",
            "todo_activities",
            "specs",
            "terminal_sessions",
            "task_bindings",
            "usage_stats",
            "usage_scan_state",
            "usage_model_stats",
            "usage_sessions",
            "schema_migrations",
            "runner_profiles",
            "runner_instances",
            "port_claims",
            "layout_snapshots",
            "session_index",
            "session_scan_state",
            "task_queue_runtime",
            "terminal_task_queues",
            "terminal_task_queue_items",
            "terminal_task_queue_permission_decisions",
            "media_nodes",
            "media_runs",
            "media_assets",
            "media_run_assets",
            "media_edges",
            "drama_projects",
            "drama_episodes",
            "drama_shots",
            "heavy_commands",
            "orchestration_leases",
        ];
        for table in &tables {
            let exists: bool = conn
                .query_row(
                    "SELECT COUNT(*) > 0 FROM sqlite_master WHERE type='table' AND name=?1",
                    [table],
                    |row| row.get(0),
                )
                .unwrap_or(false);
            assert!(exists, "Table '{}' should exist", table);
        }
    }

    #[test]
    fn migration_v37_media_schema_is_available_and_idempotent() {
        let db = Database::new_in_memory().expect("should create db");
        let conn = db.connection().expect("should get connection");
        let version: i64 = conn
            .query_row("SELECT MAX(version) FROM schema_migrations", [], |row| {
                row.get(0)
            })
            .expect("schema version");
        assert_eq!(version, MIGRATIONS.last().unwrap().version);

        let run_columns = conn
            .prepare("PRAGMA table_info(media_runs)")
            .expect("run columns")
            .query_map([], |row| row.get::<_, String>(1))
            .expect("query run columns")
            .collect::<Result<Vec<_>, _>>()
            .expect("collect run columns");
        for expected in [
            "client_request_id",
            "request_json",
            "status",
            "attempt",
            "execution_fingerprint",
            "priority",
            "cache_policy",
        ] {
            assert!(run_columns.iter().any(|column| column == expected));
        }

        // A second migration pass must be a no-op and preserve the same version.
        Database::run_migrations(&conn).expect("migrations should be idempotent");
        let version_after: i64 = conn
            .query_row("SELECT MAX(version) FROM schema_migrations", [], |row| {
                row.get(0)
            })
            .expect("schema version after rerun");
        assert_eq!(version_after, MIGRATIONS.last().unwrap().version);
    }

    #[test]
    fn test_task_bindings_plan_collaboration_columns_exist() {
        let db = Database::new_in_memory().expect("should create db");
        let conn = db.connection().expect("should get connection");
        let mut stmt = conn
            .prepare("PRAGMA table_info(task_bindings)")
            .expect("should prepare pragma");
        let columns = stmt
            .query_map([], |row| row.get::<_, String>(1))
            .expect("should query columns")
            .collect::<Result<Vec<_>, _>>()
            .expect("should collect columns");

        for expected in [
            "role",
            "parent_id",
            "plan_path",
            "normalized_plan_path",
            "pane_id",
            "tab_id",
            "resume_id",
            "metadata",
            "worker_kind",
        ] {
            assert!(
                columns.iter().any(|column| column == expected),
                "task_bindings should have column '{}'",
                expected
            );
        }
    }

    /// V23 数据清洗：对存量污染行剥 `\\?\`，且重复执行幂等。
    /// 见 docs/35-unc-path-contamination.md。
    #[test]
    fn migration_v23_strips_verbatim_prefix_and_is_idempotent() {
        let db = Database::new_in_memory().expect("should create db");
        let conn = db.connection().expect("conn");

        // 迁移已在建库时跑过，这里手动种入污染行再重放 v23 的 SQL。
        conn.execute_batch(
            r"
            INSERT INTO launch_history (project_id, project_name, project_path, launched_at, launch_cwd, workspace_path)
            VALUES
              ('dirty',      'p', 'C:\p', '2026-01-01', '\\?\C:\Users\me\proj', '\\?\C:\ws'),
              ('clean',      'p', 'C:\p', '2026-01-01', 'C:\Users\me\proj',     'C:\ws'),
              ('unc',        'p', 'C:\p', '2026-01-01', '\\?\UNC\server\share', NULL),
              ('unixish',    'p', '/p',   '2026-01-01', '/home/me/proj',        NULL);
            ",
        )
        .expect("seed");

        let v23 = MIGRATIONS
            .iter()
            .find(|m| m.version == 23)
            .expect("v23 exists");

        let read = |id: &str| -> (Option<String>, Option<String>) {
            conn.query_row(
                "SELECT launch_cwd, workspace_path FROM launch_history WHERE project_id = ?1",
                rusqlite::params![id],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .expect("row")
        };

        for pass in 1..=2 {
            conn.execute_batch(v23.up_sql).expect("apply v23");

            // 污染行被剥干净
            assert_eq!(
                read("dirty"),
                (
                    Some(r"C:\Users\me\proj".to_string()),
                    Some(r"C:\ws".to_string())
                ),
                "pass {pass}: dirty row should be stripped"
            );
            // 干净行、`\\?\UNC\` 行、Unix 风格路径一律不动
            assert_eq!(
                read("clean"),
                (
                    Some(r"C:\Users\me\proj".to_string()),
                    Some(r"C:\ws".to_string())
                ),
                "pass {pass}: clean row must not be rewritten"
            );
            assert_eq!(
                read("unc").0,
                Some(r"\\?\UNC\server\share".to_string()),
                "pass {pass}: \\\\?\\UNC\\ cannot be naively stripped"
            );
            assert_eq!(
                read("unixish").0,
                Some("/home/me/proj".to_string()),
                "pass {pass}: unix path must not be rewritten"
            );
        }
    }
}
