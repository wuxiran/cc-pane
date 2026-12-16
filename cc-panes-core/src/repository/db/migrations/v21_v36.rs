//! 迁移 V21–V36。只追加，不可修改已有项。

use super::Migration;

pub(super) const V21_V36: &[Migration] = &[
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
];
