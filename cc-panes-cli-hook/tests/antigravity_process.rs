//! 进程级 hook runner 测试：真起 `cc-panes-cli-hook` 子进程、本地假 orchestrator（HTTP），
//! 按 agy 的 hooks 协议喂 stdin，校验 stdout 与上报。
//!
//! 环境完全隔离：清空继承的环境变量，HOME / 数据目录指向临时目录，端点指向本测试的假服务器，
//! 不会碰到开发机上正在运行的 CC-Panes。

use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpListener;
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex};

use serde_json::{json, Value};

#[derive(Debug, Clone)]
struct Recorded {
    method: String,
    path: String,
    auth: Option<String>,
    body: Value,
}

/// 接任意请求都回 200 `{}` 的假 orchestrator，记下每个请求。
struct FakeOrchestrator {
    base_url: String,
    requests: Arc<Mutex<Vec<Recorded>>>,
}

impl FakeOrchestrator {
    fn start() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let base_url = format!("http://{}", listener.local_addr().unwrap());
        let requests = Arc::new(Mutex::new(Vec::new()));
        let sink = Arc::clone(&requests);
        let server = move || {
            for stream in listener.incoming() {
                let Ok(mut stream) = stream else { continue };
                let mut reader = BufReader::new(stream.try_clone().unwrap());
                let mut request_line = String::new();
                if reader.read_line(&mut request_line).unwrap_or(0) == 0 {
                    // 可达性探测：只连不发
                    continue;
                }
                let mut parts = request_line.split_whitespace();
                let method = parts.next().unwrap_or_default().to_string();
                let path = parts.next().unwrap_or_default().to_string();
                let mut content_length = 0usize;
                let mut auth = None;
                loop {
                    let mut line = String::new();
                    if reader.read_line(&mut line).unwrap_or(0) == 0 || line == "\r\n" {
                        break;
                    }
                    let (name, value) = line.split_once(':').unwrap_or((&line, ""));
                    match name.trim().to_ascii_lowercase().as_str() {
                        "content-length" => content_length = value.trim().parse().unwrap_or(0),
                        "authorization" => auth = Some(value.trim().to_string()),
                        _ => {}
                    }
                }
                let mut body = vec![0u8; content_length];
                let _ = reader.read_exact(&mut body);
                let body = serde_json::from_slice(&body).unwrap_or(Value::Null);
                sink.lock().unwrap().push(Recorded {
                    method,
                    path,
                    auth,
                    body,
                });
                let _ = stream.write_all(
                    b"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{}",
                );
            }
        };
        std::thread::Builder::new()
            .name("fake-orchestrator".to_string())
            .spawn(server)
            .expect("spawn fake orchestrator");
        Self { base_url, requests }
    }

    fn posts_to(&self, path: &str) -> Vec<Recorded> {
        self.requests
            .lock()
            .unwrap()
            .iter()
            .filter(|request| request.method == "POST" && request.path == path)
            .cloned()
            .collect()
    }
}

struct HookRun {
    stdout: String,
}

fn run_hook(
    server: &FakeOrchestrator,
    cli_tool: &str,
    subcommand: &str,
    stdin: &Value,
    extra_env: &[(&str, &str)],
) -> HookRun {
    let home = tempfile::tempdir().unwrap();
    let data = home.path().join("cc-panes-data");
    std::fs::create_dir_all(&data).unwrap();
    let mut command = Command::new(env!("CARGO_BIN_EXE_cc-panes-cli-hook"));
    command
        .arg(subcommand)
        .env_clear()
        .env("PATH", std::env::var_os("PATH").unwrap_or_default())
        .env("HOME", home.path())
        .env("USERPROFILE", home.path())
        .env("CC_PANES_DATA_DIR", &data)
        .env("CC_PANES_CLI_TOOL", cli_tool)
        .env("CC_PANES_PTY_SESSION_ID", "pty-proc-1")
        .env("CC_PANES_LAUNCH_ID", "launch-proc-1")
        .env("CC_PANES_RUNTIME_KIND", "local")
        .env("CC_PANES_PROJECT_PATH", "/work/proj")
        .env("CC_PANES_API_BASE_URL", &server.base_url)
        .env("CC_PANES_API_TOKEN", "test-token")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    // Winsock needs the system directory even in a clean subprocess. Preserve
    // only OS paths and keep config, user data and proxy settings isolated.
    #[cfg(windows)]
    for key in ["SystemRoot", "WINDIR", "COMSPEC", "PATHEXT"] {
        if let Some(value) = std::env::var_os(key) {
            command.env(key, value);
        }
    }
    command.env("TMP", home.path()).env("TEMP", home.path());
    for (key, value) in extra_env {
        command.env(key, value);
    }
    let mut child = command.spawn().unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(stdin.to_string().as_bytes())
        .unwrap();
    let output = child.wait_with_output().unwrap();
    assert!(
        output.status.success(),
        "hook exited with {:?}: {}",
        output.status,
        String::from_utf8_lossy(&output.stderr)
    );
    // A hook may report a transport failure on stderr and still exit successfully.
    if !output.stderr.is_empty() {
        eprintln!("hook stderr: {}", String::from_utf8_lossy(&output.stderr));
    }
    HookRun {
        stdout: String::from_utf8(output.stdout).unwrap(),
    }
}

/// agy 的 SessionStart：stdout 是一个 JSON 对象；上报状态机 + 把 conversationId 作为 resume id
/// 回报（cwd 取输入里的非 staging 路径）。
#[test]
fn antigravity_session_start_reports_and_answers_with_json() {
    let server = FakeOrchestrator::start();
    let payload = json!({
        "conversationId": "c9b712f8-a789-4c25-8062-897aa09eedc4",
        "cwd": "/work/proj",
        "hookEventName": "SessionStart",
        "workspacePaths": ["/work/proj"]
    });

    let run = run_hook(&server, "antigravity", "session-init", &payload, &[]);

    let stdout: Value = serde_json::from_str(run.stdout.trim()).expect("stdout must be JSON");
    assert_eq!(stdout, json!({}));
    let events = server.posts_to("/api/hook-event");
    assert_eq!(events.len(), 1);
    assert_eq!(events[0].body["ccPaneEvent"], "session-init");
    assert_eq!(events[0].body["ptySessionId"], "pty-proc-1");
    assert_eq!(events[0].auth.as_deref(), Some("Bearer test-token"));
    let started = server.posts_to("/api/terminal/session-started");
    assert_eq!(started.len(), 1);
    assert_eq!(
        started[0].body["resumeSessionId"],
        "c9b712f8-a789-4c25-8062-897aa09eedc4"
    );
    assert_eq!(started[0].body["cliTool"], "antigravity");
    assert_eq!(started[0].body["launchId"], "launch-proc-1");
    assert_eq!(started[0].body["cwd"], "/work/proj");
}

/// 输入里只有本会话 staging（启动目录未被信任）：resume 目录退回显式启动目录。
#[test]
fn antigravity_session_start_with_staging_only_falls_back_to_launch_cwd() {
    let server = FakeOrchestrator::start();
    let home = tempfile::tempdir().unwrap();
    let data = home.path().join("data");
    let staging = data.join("skill-staging").join("pty-proc-1");
    let staging = staging.to_string_lossy().into_owned();
    let payload = json!({
        "conversationId": "conv-2",
        "cwd": staging,
        "workspacePaths": [staging]
    });

    run_hook(
        &server,
        "antigravity",
        "session-init",
        &payload,
        &[
            ("CC_PANES_DATA_DIR", &data.to_string_lossy()),
            ("CC_PANES_LAUNCH_CWD", "/work/proj/sub"),
        ],
    );

    let started = server.posts_to("/api/terminal/session-started");
    assert_eq!(started.len(), 1);
    assert_eq!(started[0].body["cwd"], "/work/proj/sub");
}

/// agy 的 Stop：terminationReason=ERROR 改报 error；stdout 仍是 JSON。
#[test]
fn antigravity_stop_with_error_reports_error_event() {
    let server = FakeOrchestrator::start();
    let payload = json!({"hookEventName": "Stop", "terminationReason": "ERROR"});

    let run = run_hook(&server, "antigravity", "turn-end", &payload, &[]);

    assert_eq!(
        serde_json::from_str::<Value>(run.stdout.trim()).unwrap(),
        json!({})
    );
    let events = server.posts_to("/api/hook-event");
    assert_eq!(events.len(), 1);
    assert_eq!(events[0].body["ccPaneEvent"], "error");
}

/// 回归：非 antigravity 的 `CC_PANES_CLI_TOOL` 走原有分发——Claude 的 turn-end 输出
/// terminalSequence（OSC 777），Codex 不输出 `{}`、也不改报 error。
#[test]
fn non_antigravity_dispatch_is_unchanged() {
    let server = FakeOrchestrator::start();
    let payload = json!({"terminationReason": "ERROR"});

    let claude = run_hook(&server, "claude", "turn-end", &payload, &[]);
    let stdout: Value = serde_json::from_str(claude.stdout.trim()).unwrap();
    assert_eq!(
        stdout["terminalSequence"],
        "\u{1b}]777;notify;CCPanes;claude;turn-end\u{1b}\\"
    );

    let codex = run_hook(&server, "codex", "turn-end", &payload, &[]);
    assert!(
        codex.stdout.trim().is_empty(),
        "codex turn-end prints nothing: {:?}",
        codex.stdout
    );

    let events = server.posts_to("/api/hook-event");
    assert_eq!(events.len(), 2);
    assert!(events
        .iter()
        .all(|event| event.body["ccPaneEvent"] == "turn-end"));
    assert!(server.posts_to("/api/terminal/session-started").is_empty());
}
