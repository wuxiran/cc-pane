//! 迁移 V37 起。只追加，不可修改已有项。

use super::Migration;

pub(super) const V37_ONWARD: &[Migration] = &[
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
    // V55：画布上任务卡之间手动连的线（流程 / 关联）。父子与接续仍存在 workbench_tasks 的
    // parent_id / follows_id 上，不进这张表。只建表，旧代码不读；任务删除 / 合并时由仓储顺带清理。
    Migration {
        version: 55,
        description: "workbench task links (flow / related lines between task cards)",
        up_sql: "
            CREATE TABLE IF NOT EXISTS workbench_task_links (
                id TEXT PRIMARY KEY,
                from_task TEXT NOT NULL,
                to_task TEXT NOT NULL,
                kind TEXT NOT NULL,
                created_at TEXT NOT NULL,
                created_by TEXT NOT NULL DEFAULT 'user'
            );
            CREATE UNIQUE INDEX IF NOT EXISTS idx_workbench_links_unique
                ON workbench_task_links(from_task, to_task, kind);
            CREATE INDEX IF NOT EXISTS idx_workbench_links_to ON workbench_task_links(to_task);
        ",
    },
    // V56：工作台卡片定时（每隔 / 每天 / 每周 / 每月 / 一次 / cron）与运行历史。只建新表，
    // 旧代码不读；规则与选项存 JSON，契约加字段不用再迁移。删任务时一起删。
    Migration {
        version: 56,
        description: "workbench task schedules and schedule run history",
        up_sql: "
            CREATE TABLE IF NOT EXISTS workbench_schedules (
                id TEXT PRIMARY KEY,
                task_id TEXT NOT NULL,
                rule_json TEXT NOT NULL,
                options_json TEXT NOT NULL DEFAULT '{}',
                prompt TEXT,
                enabled INTEGER NOT NULL DEFAULT 1,
                next_run_at TEXT,
                run_count INTEGER NOT NULL DEFAULT 0,
                queued_for TEXT,
                anchor_at TEXT NOT NULL,
                last_run_at TEXT,
                created_at TEXT NOT NULL,
                updated_at TEXT NOT NULL
            );
            CREATE INDEX IF NOT EXISTS idx_workbench_schedules_task
                ON workbench_schedules(task_id);

            CREATE TABLE IF NOT EXISTS workbench_schedule_runs (
                id TEXT PRIMARY KEY,
                schedule_id TEXT NOT NULL,
                task_id TEXT NOT NULL,
                scheduled_for TEXT NOT NULL,
                fired_at TEXT NOT NULL,
                status TEXT NOT NULL,
                action TEXT,
                session_id TEXT,
                detail TEXT,
                trigger_kind TEXT NOT NULL DEFAULT 'schedule'
            );
            CREATE INDEX IF NOT EXISTS idx_workbench_schedule_runs_schedule
                ON workbench_schedule_runs(schedule_id, fired_at);
            CREATE INDEX IF NOT EXISTS idx_workbench_schedule_runs_task
                ON workbench_schedule_runs(task_id);
        ",
    },
    // V57：标签定时任务（docs/127）。只建新表，旧代码不读。
    Migration {
        version: 57,
        description: "tab schedules and tab schedule run history",
        up_sql: "
            CREATE TABLE IF NOT EXISTS tab_schedules (
                id TEXT PRIMARY KEY,
                tab_id TEXT NOT NULL,
                tab_title TEXT,
                tab_kind TEXT NOT NULL DEFAULT 'terminal',
                pane_id TEXT,
                session_id TEXT,
                project_path TEXT,
                cli_tool TEXT,
                name TEXT,
                prompt TEXT NOT NULL,
                rule_json TEXT NOT NULL,
                options_json TEXT NOT NULL DEFAULT '{}',
                enabled INTEGER NOT NULL DEFAULT 1,
                next_run_at TEXT,
                queued_for TEXT,
                run_requested_at TEXT,
                last_run_at TEXT,
                run_count INTEGER NOT NULL DEFAULT 0,
                anchor_at TEXT NOT NULL,
                closed_at TEXT,
                deleted_at TEXT,
                created_by TEXT NOT NULL DEFAULT 'user',
                created_at TEXT NOT NULL,
                updated_at TEXT NOT NULL
            );
            CREATE INDEX IF NOT EXISTS idx_tab_schedules_tab ON tab_schedules(tab_id);

            CREATE TABLE IF NOT EXISTS tab_schedule_runs (
                id TEXT PRIMARY KEY,
                schedule_id TEXT NOT NULL,
                tab_id TEXT NOT NULL,
                scheduled_for TEXT NOT NULL,
                fired_at TEXT NOT NULL,
                status TEXT NOT NULL,
                session_id TEXT,
                detail TEXT,
                trigger_kind TEXT NOT NULL DEFAULT 'schedule'
            );
            CREATE INDEX IF NOT EXISTS idx_tab_schedule_runs_schedule
                ON tab_schedule_runs(schedule_id, fired_at);
        ",
    },
    Migration {
        version: 58,
        description: "durable orchestration deliveries and passive inbox",
        up_sql: "
            CREATE TABLE IF NOT EXISTS orchestration_deliveries (
                seq INTEGER PRIMARY KEY AUTOINCREMENT,
                id TEXT NOT NULL UNIQUE,
                target TEXT NOT NULL,
                kind TEXT NOT NULL,
                state TEXT NOT NULL,
                body TEXT NOT NULL,
                created_at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP
            );
            CREATE INDEX IF NOT EXISTS idx_delivery_target ON orchestration_deliveries(target,kind,state);
        ",
    },
    Migration {
        version: 59,
        description: "immutable effective launch configuration fingerprint",
        up_sql: "ALTER TABLE launch_history ADD COLUMN launch_snapshot TEXT;",
    },
    Migration {
        version: 60,
        description: "review decisions pinned to Git objects and binding revision",
        up_sql: "
            CREATE TABLE IF NOT EXISTS code_reviews (
                binding_id TEXT NOT NULL REFERENCES task_bindings(id) ON DELETE CASCADE,
                revision INTEGER NOT NULL,
                session_id TEXT NOT NULL,
                commit_id TEXT NOT NULL,
                tree_id TEXT NOT NULL,
                verdict TEXT NOT NULL,
                PRIMARY KEY(binding_id,revision)
            );
        ",
    },
];
