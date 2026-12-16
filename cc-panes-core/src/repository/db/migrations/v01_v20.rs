//! 迁移 V1–V20。只追加，不可修改已有项。

use super::Migration;

pub(super) const V01_V20: &[Migration] = &[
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
];
