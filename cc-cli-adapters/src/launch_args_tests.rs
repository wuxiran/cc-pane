//! 15 个 CLI × Local / Wsl / Ssh 的启动参数矩阵。期望值逐个写明，不从实现推导。

use super::*;
use crate::CliToolRegistry;
use serde_json::json;
use std::sync::Arc;

const RUNTIMES: [LaunchRuntime; 3] = [LaunchRuntime::Local, LaunchRuntime::Wsl, LaunchRuntime::Ssh];
const PROMPT: &str = "fix the flaky test";
const SECRET: &str = "sk-launch-secret";

/// 一个选项在某个 CLI 上的落点。
#[derive(Clone, Copy, Debug)]
enum Via {
    /// 追加这些参数（顺序连续）。
    Args(&'static [&'static str]),
    Env(&'static str, &'static str),
    /// 调用方写进每会话配置文件，参数里没有、也不算丢弃。
    ConfigFile,
    Dropped,
}
use Via::{Args, ConfigFile, Dropped, Env};

struct Row {
    id: &'static str,
    /// 裸启动参数：本机 / WSL / SSH。
    plain: [&'static [&'static str]; 3],
    yolo: [Via; 3],
    resume: [Via; 3],
    prompt: [Via; 3],
    effort: [Via; 3],
}

const fn all(via: Via) -> [Via; 3] {
    [via, via, via]
}

const NONE: &[&str] = &[];
const CODEX_TUI: &[&str] = &[
    "-c",
    "tui.terminal_title=[\"activity\",\"project\",\"thread-id\"]",
    "-c",
    "tui.fullscreen_transcript=true",
];
const CODEX_TUI_WSL: &[&str] = &[
    "-c",
    "tui.terminal_title=[\"activity\",\"project\",\"thread-id\"]",
    "-c",
    "tui.fullscreen_transcript=true",
    "-C",
    "/srv/app",
];
const CURSOR_PLAIN: &[&str] = &["--trust", "--workspace", "/srv/app", "--approve-mcps"];
const CODEX_YOLO: Via = Args(&["--dangerously-bypass-approvals-and-sandbox"]);
const CLAUDE_YOLO: Via = Args(&["--dangerously-skip-permissions"]);

fn rows() -> Vec<Row> {
    let bare = [NONE; 3];
    let positional = all(Args(&[PROMPT]));
    vec![
        Row {
            id: "claude",
            plain: bare,
            yolo: all(CLAUDE_YOLO),
            resume: all(Args(&["--resume", "res-1"])),
            prompt: all(Args(&["--", PROMPT])),
            effort: all(Env("MAX_THINKING_TOKENS", "16000")),
        },
        Row {
            id: "codex",
            plain: [CODEX_TUI, CODEX_TUI_WSL, &["--full-auto"]],
            yolo: all(CODEX_YOLO),
            resume: all(Args(&["resume", "res-1"])),
            prompt: positional,
            effort: all(Args(&["-c", "model_reasoning_effort=high"])),
        },
        Row {
            id: "gemini",
            plain: bare,
            yolo: all(Args(&["--approval-mode=yolo"])),
            resume: all(Dropped),
            prompt: positional,
            effort: all(Dropped),
        },
        Row {
            id: "kimi",
            plain: bare,
            yolo: all(Args(&["--yolo"])),
            resume: all(Dropped),
            prompt: positional,
            effort: all(Dropped),
        },
        Row {
            id: "opencode",
            plain: bare,
            yolo: [ConfigFile, ConfigFile, Dropped],
            resume: all(Args(&["--session", "res-1"])),
            prompt: all(Args(&["--prompt", PROMPT])),
            effort: all(Dropped),
        },
        Row {
            id: "cursor",
            plain: [CURSOR_PLAIN, CURSOR_PLAIN, NONE],
            yolo: all(Args(&["--force"])),
            resume: all(Args(&["--resume", "res-1"])),
            prompt: positional,
            effort: all(Dropped),
        },
        Row {
            id: "grok",
            plain: bare,
            yolo: all(Args(&["--always-approve"])),
            resume: all(Args(&["--resume", "res-1"])),
            prompt: positional,
            effort: all(Args(&["--reasoning-effort", "high"])),
        },
        Row {
            // Pi 没有权限确认，始终全自动，也就没有可传的 flag
            id: "pi",
            plain: bare,
            yolo: all(Dropped),
            resume: all(Args(&["--session", "res-1"])),
            prompt: positional,
            effort: all(Args(&["--thinking", "high"])),
        },
        Row {
            id: "omp",
            plain: bare,
            yolo: all(Args(&["--yolo"])),
            resume: all(Args(&["--session", "res-1"])),
            prompt: positional,
            effort: all(Args(&["--thinking", "high"])),
        },
        Row {
            id: "jcode",
            plain: [&["--no-update"]; 3],
            yolo: all(Dropped),
            resume: all(Args(&["--resume", "res-1"])),
            prompt: all(Dropped),
            effort: all(Env("JCODE_OPENAI_REASONING_EFFORT", "high")),
        },
        Row {
            id: "antigravity",
            plain: bare,
            yolo: all(CLAUDE_YOLO),
            resume: all(Args(&["--conversation", "res-1"])),
            prompt: all(Args(&["--prompt-interactive", PROMPT])),
            effort: [Args(&["--effort", "high"]), Dropped, Dropped],
        },
        Row {
            id: "kiro",
            plain: bare,
            yolo: all(Dropped),
            resume: all(Dropped),
            prompt: all(Args(&["chat", PROMPT])),
            effort: all(Dropped),
        },
        Row {
            id: "fx",
            plain: bare,
            yolo: all(Dropped),
            resume: all(Dropped),
            prompt: all(Dropped),
            effort: all(Dropped),
        },
        Row {
            id: "muse",
            plain: bare,
            yolo: all(Dropped),
            resume: all(Dropped),
            prompt: all(Dropped),
            effort: all(Dropped),
        },
        Row {
            id: "freehand",
            plain: bare,
            yolo: all(Dropped),
            resume: all(Args(&["--resume", "res-1"])),
            prompt: positional,
            effort: all(Args(&["--effort", "high"])),
        },
    ]
}

fn adapter(id: &str) -> Arc<dyn CliToolAdapter> {
    Arc::clone(
        CliToolRegistry::with_builtin_adapters()
            .get(id)
            .unwrap_or_else(|| panic!("adapter {id}")),
    )
}

fn options(entries: &[(&str, Value)]) -> HashMap<String, Value> {
    entries
        .iter()
        .map(|(key, value)| (key.to_string(), value.clone()))
        .collect()
}

fn input<'a>(
    runtime: LaunchRuntime,
    adapter_options: &'a HashMap<String, Value>,
) -> LaunchArgsInput<'a> {
    LaunchArgsInput {
        // 本机由适配器读 CLI 设置得到；另两种运行时保持 Unknown
        selected_model: match runtime {
            LaunchRuntime::Local => SelectedModel::CliDefault,
            _ => SelectedModel::Unknown,
        },
        ..LaunchArgsInput::new(runtime, "/srv/app", adapter_options)
    }
}

fn provider(provider_type: &str) -> CliProvider {
    CliProvider {
        id: "p1".into(),
        name: "P1".into(),
        provider_type: provider_type.into(),
        api_key: Some(SECRET.into()),
        ..Default::default()
    }
}

fn contains_run(args: &[String], expected: &[&str]) -> bool {
    args.windows(expected.len())
        .any(|window| window.iter().zip(expected).all(|(a, b)| a == b))
}

fn count(args: &[String], needle: &str) -> usize {
    args.iter().filter(|arg| arg.contains(needle)).count()
}

fn check(
    id: &str,
    runtime: LaunchRuntime,
    option: &str,
    via: Via,
    plain: &LaunchArgs,
    got: &LaunchArgs,
) {
    let at = format!("{id} {runtime:?} {option}: {got:?}");
    let reported = got.dropped.contains(&option);
    match via {
        Args(expected) => {
            assert!(contains_run(&got.args, expected), "{at}");
            assert!(!reported, "{at}");
        }
        Env(key, value) => {
            assert_eq!(got.env.get(key).map(String::as_str), Some(value), "{at}");
            assert!(!reported, "{at}");
        }
        ConfigFile => {
            assert_eq!(got.args, plain.args, "{at}");
            assert!(!reported, "{at}");
        }
        Dropped => {
            assert_eq!(got.args, plain.args, "{at}");
            assert_eq!(got.env, plain.env, "{at}");
            assert!(reported, "{at}");
        }
    }
}

#[test]
fn matrix_covers_every_builtin_cli() {
    let mut expected: Vec<String> = CliToolRegistry::with_builtin_adapters()
        .list_tools()
        .iter()
        .map(|info| info.id.clone())
        .collect();
    let mut covered: Vec<String> = rows().iter().map(|row| row.id.to_string()).collect();
    expected.sort();
    covered.sort();
    assert_eq!(covered, expected);
    assert_eq!(covered.len(), 15);
}

#[test]
fn every_cli_and_runtime_passes_or_reports_each_option() {
    let none = HashMap::new();
    let effort = options(&[("effort", json!("high"))]);
    for row in rows() {
        let adapter = adapter(row.id);
        for (index, runtime) in RUNTIMES.into_iter().enumerate() {
            let plain = adapter.launch_args(&input(runtime, &none)).unwrap();
            assert_eq!(plain.args, row.plain[index], "{} {runtime:?}", row.id);
            assert!(plain.dropped.is_empty(), "{} {plain:?}", row.id);

            let mut yolo = input(runtime, &none);
            yolo.yolo_mode = true;
            let mut resume = input(runtime, &none);
            resume.resume_id = Some("res-1");
            let mut prompt = input(runtime, &none);
            prompt.initial_prompt = Some(PROMPT);
            for (option, via, case) in [
                ("yolo", row.yolo[index], yolo),
                ("resume", row.resume[index], resume),
                ("prompt", row.prompt[index], prompt),
                ("effort", row.effort[index], input(runtime, &effort)),
            ] {
                let got = adapter.launch_args(&case).unwrap();
                check(row.id, runtime, option, via, &plain, &got);
            }
        }
    }
}

/// 全部选项一起给：prompt 恰好出现一次且在最后，密钥不进参数。
#[test]
fn combined_launch_keeps_one_trailing_prompt_and_no_secret() {
    let options = options(&[
        ("effort", json!("high")),
        ("verbose", json!(true)),
        ("maxTurns", json!(3)),
        ("extraArgs", json!(["--custom-flag"])),
        (crate::MODEL_ID_OPTION, json!("model-1")),
    ]);
    for row in rows() {
        let adapter = adapter(row.id);
        let kinds = adapter.capabilities().compatible_provider_types.clone();
        for (index, runtime) in RUNTIMES.into_iter().enumerate() {
            let providers = kinds.iter().map(|kind| Some(provider(kind)));
            for provider in std::iter::once(None).chain(providers) {
                let mut case = input(runtime, &options);
                case.provider = provider.as_ref();
                case.yolo_mode = true;
                case.resume_id = Some("res-1");
                case.append_system_prompt = Some("be brief");
                case.initial_prompt = Some(PROMPT);
                let got = adapter.launch_args(&case).unwrap();
                let at = format!("{} {runtime:?} {got:?}", row.id);

                if matches!(row.prompt[index], Dropped) {
                    assert_eq!(count(&got.args, PROMPT), 0, "{at}");
                    assert!(got.dropped.contains(&"prompt"), "{at}");
                } else {
                    assert_eq!(count(&got.args, PROMPT), 1, "{at}");
                    assert_eq!(got.args.last().map(String::as_str), Some(PROMPT), "{at}");
                }
                assert_eq!(count(&got.args, SECRET), 0, "{at}");
                assert_eq!(
                    count(&got.args, "--custom-flag") == 1,
                    !got.dropped.contains(&"extraArgs"),
                    "{at}"
                );
                assert!(
                    got.args.iter().filter(|arg| *arg == "--model").count() <= 1,
                    "{at}"
                );
                assert!(
                    !format!("{got:?}").contains(SECRET),
                    "Debug must redact env"
                );
            }
        }
    }
}

/// 回归：WSL 的 Omp 与托管 Kimi 曾把 prompt 推两次；Kimi 还多传一个 `--model`。
#[test]
fn wsl_omp_and_managed_kimi_pass_the_prompt_once() {
    let none = HashMap::new();
    let mut omp = input(LaunchRuntime::Wsl, &none);
    omp.initial_prompt = Some(PROMPT);
    assert_eq!(adapter("omp").launch_args(&omp).unwrap().args, [PROMPT]);

    let options = options(&[(crate::MODEL_ID_OPTION, json!("kimi-for-coding"))]);
    let managed = provider("kimi");
    let mut kimi = input(LaunchRuntime::Wsl, &options);
    kimi.provider = Some(&managed);
    kimi.initial_prompt = Some(PROMPT);
    let launch = adapter("kimi").launch_args(&kimi).unwrap();
    assert_eq!(launch.args, [PROMPT]);
    assert_eq!(launch.env["KIMI_MODEL_NAME"], "kimi-for-coding");
    assert_eq!(launch.env["KIMI_MODEL_API_KEY"], SECRET);
}

#[test]
fn managed_kimi_needs_a_model_except_over_ssh_where_it_is_reported() {
    let none = HashMap::new();
    let managed = provider("kimi");
    for runtime in [LaunchRuntime::Local, LaunchRuntime::Wsl] {
        let mut case = input(runtime, &none);
        case.provider = Some(&managed);
        assert!(adapter("kimi").launch_args(&case).is_err());
    }
    let mut ssh = input(LaunchRuntime::Ssh, &none);
    ssh.provider = Some(&managed);
    let launch = adapter("kimi").launch_args(&ssh).unwrap();
    assert!(launch.args.is_empty() && launch.env.is_empty());
    assert_eq!(launch.dropped, ["providerSelection"]);
}

/// SSH 下 Codex：非 YOLO 是 `--full-auto`，YOLO 换成绕过参数且不叠加；两种都只出现一种。
#[test]
fn ssh_codex_swaps_full_auto_for_bypass() {
    let native = options(&[(
        crate::NATIVE_CODEX_CONFIG_OPTION,
        json!(["service_tier=\"fast\""]),
    )]);
    let mut case = input(LaunchRuntime::Ssh, &native);
    let codex = adapter("codex");
    assert_eq!(
        codex.launch_args(&case).unwrap().args,
        ["--full-auto", "-c", "service_tier=\"fast\""]
    );
    case.yolo_mode = true;
    assert_eq!(
        codex.launch_args(&case).unwrap().args,
        [
            "--dangerously-bypass-approvals-and-sandbox",
            "-c",
            "service_tier=\"fast\""
        ]
    );
}

/// WSL 的 Codex：`-C` 与所有 option 都在 resume 子命令之前；登录目录启动不传 `-C`。
#[test]
fn wsl_codex_places_options_before_resume_and_skips_home_dir() {
    let options = options(&[("effort", json!("max")), ("extraArgs", json!(["--search"]))]);
    let mut case = input(LaunchRuntime::Wsl, &options);
    case.yolo_mode = true;
    case.resume_id = Some("res-1");
    case.initial_prompt = Some(PROMPT);
    case.append_system_prompt = Some("profile skill");
    case.mcp_args = vec!["-c".into(), "mcp_servers.x.url=\"u\"".into()];
    case.mcp_isolation_args = vec!["--disable".into(), "plugins".into()];
    let codex = adapter("codex");
    let args = codex.launch_args(&case).unwrap().args;
    let resume = args.iter().position(|arg| arg == "resume").unwrap();
    assert_eq!(args[resume..], ["resume", "res-1", PROMPT]);
    for expected in [
        &["-C", "/srv/app"][..],
        &["-c", "model_reasoning_effort=xhigh"],
        &["-c", "developer_instructions=\"profile skill\""],
        &["-c", "mcp_servers.x.url=\"u\""],
        &["--disable", "plugins"],
        &["--dangerously-bypass-approvals-and-sandbox"],
        &["--search"],
    ] {
        assert!(
            contains_run(&args[..resume], expected),
            "{expected:?} {args:?}"
        );
    }

    case.launch_dir = "";
    let args = codex.launch_args(&case).unwrap().args;
    assert!(!args.iter().any(|arg| arg == "-C"), "{args:?}");
}

#[test]
fn opencode_qualifies_the_model_with_the_provider_once() {
    let open_ai = provider("open_ai");
    for (model, expected) in [("gpt-5.4", "openai/gpt-5.4"), ("custom/x", "custom/x")] {
        let options = options(&[(crate::MODEL_ID_OPTION, json!(model))]);
        let mut case = input(LaunchRuntime::Wsl, &options);
        case.provider = Some(&open_ai);
        assert_eq!(
            adapter("opencode").launch_args(&case).unwrap().args,
            ["--model", expected]
        );
    }
}

/// WSL 工作空间启动：Cursor 的工作区是启动目录；只读请求不再静默丢失。
#[test]
fn wsl_cursor_uses_the_launch_dir_and_honors_read_only() {
    let options = options(&[("readOnly", json!(true))]);
    let mut case = input(LaunchRuntime::Wsl, &options);
    case.workspace_path = Some("/srv");
    case.launch_dir = "/srv";
    assert_eq!(
        adapter("cursor").launch_args(&case).unwrap().args,
        [
            "--trust",
            "--workspace",
            "/srv",
            "--approve-mcps",
            "--mode",
            "ask"
        ]
    );
}

/// agy 在 WSL / SSH 做不到的选项逐个上报（docs/122「运行时」）。
#[test]
fn antigravity_reports_local_only_options_elsewhere() {
    let options = options(&[("effort", json!("high")), ("verbose", json!(true))]);
    for (runtime, expected) in [
        (LaunchRuntime::Local, vec![]),
        (
            LaunchRuntime::Wsl,
            vec!["systemPrompt", "verbose", "projectDir", "effort"],
        ),
        (
            LaunchRuntime::Ssh,
            vec![
                "systemPrompt",
                "verbose",
                "projectDir",
                "providerSelection",
                "effort",
            ],
        ),
    ] {
        let key = provider("gemini");
        let mut case = input(runtime, &options);
        case.provider = Some(&key);
        case.workspace_path = Some("/srv");
        case.launch_dir = "/srv";
        case.append_system_prompt = Some("be brief");
        let launch = adapter("antigravity").launch_args(&case).unwrap();
        assert_eq!(launch.dropped, expected, "{runtime:?}");
    }
}
