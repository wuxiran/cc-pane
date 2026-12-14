use std::path::PathBuf;

use serde_json::json;

use super::fixtures::{Golden, DOWNLINKS, SNAPSHOT, UPLINKS};
use super::*;

fn canonical_uplink(file: &str) -> ControlUplink {
    match file {
        "up_ui_provider_hello.json" => ControlUplink::UiProviderHello(UiProviderHello {
            protocol: 1,
            instance_id: "app-4242-18f0c0ffee".to_string(),
            capabilities: vec![
                capabilities::UI_PROVIDER_V1.to_string(),
                capabilities::ORCHESTRATOR_EVENT_V1.to_string(),
                capabilities::UI_CALL_HANDSHAKE_V1.to_string(),
            ],
            orchestrator_protocol: 1,
            app_version: "0.13.10".to_string(),
            bridge_endpoint: Some(BridgeEndpoint {
                url: "http://127.0.0.1:53117".to_string(),
                token: "bridge-token".to_string(),
            }),
        }),
        "up_ui_accept.json" => ControlUplink::UiAccept(UiAccept {
            call_id: "ui-7".to_string(),
        }),
        "up_ui_result_ok.json" => {
            ControlUplink::UiResult(UiResult::ok("ui-7", "{\"tabId\":\"browser-1\"}"))
        }
        "up_ui_result_error.json" => ControlUplink::UiResult(UiResult::err(
            "ui-8",
            UiError::new(
                codes::UI_CALL_EXECUTION_TIMEOUT,
                "desktop execution deadline 30000ms elapsed; the tool may have run",
            ),
        )),
        "up_ui_busy.json" => ControlUplink::UiBusy(UiBusy {
            call_id: "ui-9".to_string(),
            reason: Some("frontend not ready".to_string()),
        }),
        "up_launch_ack.json" => ControlUplink::LaunchAck(LaunchAck {
            session_id: "sess-1".to_string(),
            tab_id: Some("tab-1".to_string()),
        }),
        other => panic!("no canonical uplink for {other}"),
    }
}

fn canonical_downlink(file: &str) -> ControlDownlink {
    match file {
        "down_ui_provider_welcome.json" => ControlDownlink::UiProviderWelcome(UiProviderWelcome {
            protocol: 1,
            accepted: true,
            primary: true,
            host: HostRole::Vacant,
            lease_epoch: Some(3),
            capabilities: vec![
                capabilities::UI_PROVIDER_V1.to_string(),
                capabilities::UI_CALL_HANDSHAKE_V1.to_string(),
            ],
            reason: None,
        }),
        "down_ui_call.json" => ControlDownlink::UiCall(UiCall {
            call_id: "ui-7".to_string(),
            tool: "open_browser_tab".to_string(),
            surface: ToolSurface::Core,
            args: json!({ "url": "https://example.com", "background": false }),
            caller_launch_id: Some("launch-1".to_string()),
            caller_bot_id: None,
            deadline_ms: 32_000,
        }),
        "down_ui_go.json" => ControlDownlink::UiGo(UiGo {
            call_id: "ui-7".to_string(),
            deadline_ms: 30_000,
        }),
        "down_ui_cancel.json" => ControlDownlink::UiCancel(UiCancel {
            call_id: "ui-7".to_string(),
            reason: UiCancelReason::ClientCancelled,
        }),
        "down_orchestrator_event.json" => ControlDownlink::OrchestratorEvent(OrchestratorEvent {
            event: "workflow-changed".to_string(),
            payload: json!({ "id": "wf-1" }),
        }),
        other => panic!("no canonical downlink for {other}"),
    }
}

fn canonical_snapshot() -> OrchestratorSnapshot {
    OrchestratorSnapshot {
        protocol: 1,
        host: OrchestratorHostState {
            role: HostRole::Daemon,
            epoch: Some(3),
            port: Some(47821),
            lifecycle: "ready".to_string(),
        },
        workflows: vec![WorkflowStamp {
            id: "wf-1".to_string(),
            updated_at: "2026-12-14T08:00:00Z".to_string(),
        }],
        pending_launches: vec![PendingLaunch {
            session_id: "sess-1".to_string(),
            payload: json!({
                "taskId": "task-1",
                "sessionId": "sess-1",
                "projectPath": "/work/demo",
                "projectId": "p1",
            }),
        }],
        pending_notifications: vec![NotificationDigest {
            dedupe_key: "approval:wf-1".to_string(),
            title: "Stage awaiting approval".to_string(),
            body: Some("wf-1 / review".to_string()),
            count: 2,
            last_at_ms: 1_765_699_200_000,
        }],
    }
}

fn pretty<T: serde::Serialize>(value: &T) -> String {
    let mut text = serde_json::to_string_pretty(value).expect("serialize");
    text.push('\n');
    text
}

fn golden_path(golden: &Golden) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("testdata/control_v1")
        .join(golden.file)
}

/// 金样与 Rust 值逐字节一致；`CC_PANES_BLESS_CONTROL_GOLDEN=1` 时重写。
fn check_golden(golden: &Golden, expected: String) {
    if std::env::var_os("CC_PANES_BLESS_CONTROL_GOLDEN").is_some() {
        std::fs::write(golden_path(golden), &expected).expect("bless golden");
        return;
    }
    assert_eq!(
        golden.json, expected,
        "{} drifted from its canonical value; re-bless only if the protocol change is intended",
        golden.file
    );
}

#[test]
fn golden_fixtures_match_canonical_values() {
    for golden in UPLINKS {
        let value = canonical_uplink(golden.file);
        check_golden(golden, pretty(&value));
    }
    for golden in DOWNLINKS {
        let value = canonical_downlink(golden.file);
        check_golden(golden, pretty(&value));
    }
    check_golden(&SNAPSHOT, pretty(&canonical_snapshot()));
}

#[test]
fn every_golden_round_trips_through_parse() {
    for golden in UPLINKS {
        let parsed = ControlUplink::parse(golden.json)
            .unwrap_or_else(|e| panic!("{}: {e}", golden.file))
            .unwrap_or_else(|| panic!("{} not recognised as uplink", golden.file));
        assert_eq!(parsed, canonical_uplink(golden.file), "{}", golden.file);
        let wire: serde_json::Value = serde_json::from_str(&parsed.to_json()).unwrap();
        assert_eq!(wire["type"], golden.kind, "{}", golden.file);
        assert_eq!(
            ControlUplink::parse(&parsed.to_json()).unwrap(),
            Some(parsed)
        );
        // 方向不能串：上行金样不是下行消息。
        assert_eq!(
            ControlDownlink::parse(golden.json).unwrap(),
            None,
            "{}",
            golden.file
        );
    }
    for golden in DOWNLINKS {
        let parsed = ControlDownlink::parse(golden.json)
            .unwrap_or_else(|e| panic!("{}: {e}", golden.file))
            .unwrap_or_else(|| panic!("{} not recognised as downlink", golden.file));
        assert_eq!(parsed, canonical_downlink(golden.file), "{}", golden.file);
        let wire: serde_json::Value = serde_json::from_str(&parsed.to_json()).unwrap();
        assert_eq!(wire["type"], golden.kind, "{}", golden.file);
        assert_eq!(
            ControlDownlink::parse(&parsed.to_json()).unwrap(),
            Some(parsed)
        );
        assert_eq!(
            ControlUplink::parse(golden.json).unwrap(),
            None,
            "{}",
            golden.file
        );
    }
    let snapshot: OrchestratorSnapshot = serde_json::from_str(SNAPSHOT.json).unwrap();
    assert_eq!(snapshot, canonical_snapshot());
}

#[test]
fn every_message_type_has_a_golden() {
    for kind in ControlUplink::TYPES {
        assert!(
            UPLINKS.iter().any(|g| g.kind == *kind),
            "uplink {kind} has no golden fixture"
        );
    }
    for kind in ControlDownlink::TYPES {
        assert!(
            DOWNLINKS.iter().any(|g| g.kind == *kind),
            "downlink {kind} has no golden fixture"
        );
    }
}

#[test]
fn wire_field_names_are_the_documented_ones() {
    // docs/123 §4.1 / §4.2 的字段名就是契约，金样之外再钉一次关键键名，
    // 防止有人同时改了 Rust 值和金样（bless）却没意识到改的是线上格式。
    let call: serde_json::Value = serde_json::from_str(DOWNLINKS[1].json).unwrap();
    for key in [
        "type",
        "callId",
        "tool",
        "surface",
        "args",
        "callerLaunchId",
        "deadlineMs",
    ] {
        assert!(call.get(key).is_some(), "uiCall lacks {key}");
    }
    let hello: serde_json::Value = serde_json::from_str(UPLINKS[0].json).unwrap();
    for key in [
        "protocol",
        "instanceId",
        "capabilities",
        "orchestratorProtocol",
        "appVersion",
        "bridgeEndpoint",
    ] {
        assert!(hello.get(key).is_some(), "uiProviderHello lacks {key}");
    }
    let welcome: serde_json::Value = serde_json::from_str(DOWNLINKS[0].json).unwrap();
    assert_eq!(welcome["host"], "none");
    assert_eq!(welcome["leaseEpoch"], 3);
    // 执行握手（docs/123 §4.2）。
    let go: serde_json::Value = serde_json::from_str(golden("down_ui_go.json").json).unwrap();
    assert_eq!(go["type"], "uiGo");
    assert_eq!(go["callId"], "ui-7");
    assert_eq!(go["deadlineMs"], 30_000);
    let accept: serde_json::Value = serde_json::from_str(golden("up_ui_accept.json").json).unwrap();
    assert_eq!(accept, json!({ "type": "uiAccept", "callId": "ui-7" }));
    assert_eq!(capabilities::UI_CALL_HANDSHAKE_V1, "ui_call_handshake_v1");
    assert!(hello["capabilities"]
        .as_array()
        .unwrap()
        .contains(&json!("ui_call_handshake_v1")));
    assert!(welcome["capabilities"]
        .as_array()
        .unwrap()
        .contains(&json!("ui_call_handshake_v1")));
}

fn golden(file: &str) -> &'static Golden {
    UPLINKS
        .iter()
        .chain(DOWNLINKS)
        .find(|g| g.file == file)
        .unwrap_or_else(|| panic!("no golden {file}"))
}

#[test]
fn legacy_and_unrelated_messages_are_not_claimed() {
    // 终端 daemon 既有的 control 消息必须原样留给旧解析器。
    for text in [
        r#"{"type":"hiddenSessions","sessions":["a"]}"#,
        r#"{"type":"identityAck","events":[]}"#,
        r#"{"type":"outputAck","sessions":[]}"#,
        r#"{"type":"sharedMcpUrls","servers":[]}"#,
        r#"{"type":"sessionKilled","sessionId":"s"}"#,
        r#"{"type":"notifier","event":"cleanup","sessionId":"s"}"#,
        r#"{"type":"uiSomethingFromTheFuture","x":1}"#,
    ] {
        assert_eq!(ControlUplink::parse(text).unwrap(), None, "{text}");
        assert_eq!(ControlDownlink::parse(text).unwrap(), None, "{text}");
    }
}

#[test]
fn malformed_protocol_messages_are_errors_not_silently_ignored() {
    // 类型认识但缺必填字段：报错留痕，而不是当成「不是我的消息」。
    assert!(ControlUplink::parse(r#"{"type":"uiResult","ok":true}"#).is_err());
    assert!(ControlDownlink::parse(r#"{"type":"uiCall","callId":"x"}"#).is_err());
    assert!(ControlUplink::parse("not json").is_err());
    assert!(ControlUplink::parse(r#"{"noType":1}"#).is_err());
}

#[test]
fn hello_from_a_minimal_or_newer_peer_degrades_instead_of_failing() {
    let minimal =
        ControlUplink::parse(r#"{"type":"uiProviderHello","protocol":1,"instanceId":"a"}"#)
            .unwrap()
            .unwrap();
    let ControlUplink::UiProviderHello(hello) = minimal else {
        panic!("expected hello");
    };
    assert!(hello.capabilities.is_empty());
    assert_eq!(hello.orchestrator_protocol, 0);
    assert_eq!(hello.bridge_endpoint, None);

    let newer = ControlUplink::parse(
        r#"{"type":"uiProviderHello","protocol":9,"instanceId":"b",
            "capabilities":["ui_provider_v1","teleport_v3"],"futureField":{"x":1}}"#,
    )
    .unwrap()
    .unwrap();
    let ControlUplink::UiProviderHello(hello) = newer else {
        panic!("expected hello");
    };
    assert_eq!(hello.protocol, 9);
    assert!(hello.has_capability(capabilities::UI_PROVIDER_V1));
    assert!(!hello.has_capability(capabilities::WORKFLOW_LEASE_V1));
}

#[test]
fn unknown_enum_values_from_newer_peers_degrade() {
    let welcome = ControlDownlink::parse(
        r#"{"type":"uiProviderWelcome","protocol":2,"accepted":true,"primary":false,"host":"cluster"}"#,
    )
    .unwrap()
    .unwrap();
    let ControlDownlink::UiProviderWelcome(welcome) = welcome else {
        panic!("expected welcome");
    };
    assert_eq!(welcome.host, HostRole::Unknown);
    assert_eq!(welcome.lease_epoch, None);

    let cancel =
        ControlDownlink::parse(r#"{"type":"uiCancel","callId":"c","reason":"solarFlare"}"#)
            .unwrap()
            .unwrap();
    assert_eq!(
        cancel,
        ControlDownlink::UiCancel(UiCancel {
            call_id: "c".to_string(),
            reason: UiCancelReason::Unknown,
        })
    );

    let call = ControlDownlink::parse(
        r#"{"type":"uiCall","callId":"c","tool":"list_panes","surface":"hyper","deadlineMs":5}"#,
    )
    .unwrap()
    .unwrap();
    let ControlDownlink::UiCall(call) = call else {
        panic!("expected call");
    };
    assert_eq!(call.surface, ToolSurface::Unknown);
    assert_eq!(call.args, serde_json::Value::Null);
}

#[test]
fn snapshot_from_an_older_daemon_defaults_missing_lists() {
    let snapshot: OrchestratorSnapshot =
        serde_json::from_str(r#"{"protocol":1,"host":{"role":"none","lifecycle":"stopped"}}"#)
            .unwrap();
    assert_eq!(snapshot.host, OrchestratorHostState::vacant());
    assert!(snapshot.workflows.is_empty());
    assert!(snapshot.pending_launches.is_empty());
    assert!(snapshot.pending_notifications.is_empty());
}

#[test]
fn ui_result_folds_into_text_or_error() {
    assert_eq!(UiResult::ok("c", "hi").into_outcome(), Ok("hi".to_string()));
    let failure = UiError::new(codes::DESKTOP_NOT_READY, "nope");
    assert_eq!(
        UiResult::err("c", failure.clone()).into_outcome(),
        Err(failure)
    );
    let bare = UiResult {
        call_id: "c".to_string(),
        ok: false,
        text: None,
        error: None,
        is_error: false,
    };
    assert_eq!(bare.into_outcome().unwrap_err().code, codes::UI_TOOL_FAILED);
}

/// S8b-3（`ui_tool_forward_v1`）：工具回 `isError` 时原样带回正文；不认识 `isError` 的对端
/// 读到的仍是失败（`ok = false` + `UI_TOOL_FAILED`），不会当成成功。
#[test]
fn tool_error_result_carries_the_raw_body_and_degrades_to_a_failure() {
    let result = UiResult::tool_error("c", "错误: 面板不存在");
    let wire = serde_json::to_value(&result).unwrap();
    assert_eq!(wire["isError"], true);
    assert_eq!(wire["ok"], false);
    assert_eq!(wire["text"], "错误: 面板不存在");
    assert_eq!(
        result.clone().into_reply(),
        UiReply::ToolError("错误: 面板不存在".to_string())
    );
    // 旧读法：失败，正文在 message 里。
    let legacy = result.into_outcome().unwrap_err();
    assert_eq!(legacy.code, codes::UI_TOOL_FAILED);
    assert_eq!(legacy.message, "错误: 面板不存在");

    // 普通结果不带 isError 字段（字节与 S7 相同），并按原样折开。
    let ok = serde_json::to_value(UiResult::ok("c", "hi")).unwrap();
    assert!(ok.get("isError").is_none(), "{ok}");
    assert_eq!(
        UiResult::ok("c", "hi").into_reply(),
        UiReply::Text("hi".to_string())
    );
    let failure = UiError::new(codes::DESKTOP_NOT_READY, "nope");
    assert_eq!(
        UiResult::err("c", failure.clone()).into_reply(),
        UiReply::Failed(failure)
    );
    // 旧桌面发来的结果没有 isError：缺省为 false。
    let parsed: UiResult =
        serde_json::from_value(json!({"callId": "c", "ok": true, "text": "x"})).unwrap();
    assert!(!parsed.is_error);
}

/// `callerBotId` 可缺省：旧 daemon 不发它，新字段缺失时为 None；为 None 时不上线。
#[test]
fn caller_bot_id_is_optional_on_the_wire() {
    let parsed: UiCall = serde_json::from_value(json!({
        "callId": "ui-1", "tool": "get_bot", "surface": "full", "args": {}, "deadlineMs": 10
    }))
    .unwrap();
    assert_eq!(parsed.caller_bot_id, None);
    let with_bot = UiCall {
        caller_bot_id: Some("b1".to_string()),
        ..parsed.clone()
    };
    let wire = serde_json::to_value(&with_bot).unwrap();
    assert_eq!(wire["callerBotId"], "b1");
    assert!(serde_json::to_value(&parsed)
        .unwrap()
        .get("callerBotId")
        .is_none());
}

#[test]
fn retryable_flag_follows_the_error_code() {
    for code in [
        codes::DESKTOP_NOT_RUNNING,
        codes::DESKTOP_NOT_READY,
        codes::DESKTOP_BUSY,
    ] {
        assert!(UiError::new(code, "").retryable, "{code}");
    }
    for code in [
        codes::DESKTOP_DISCONNECTED,
        codes::UI_CALL_TIMEOUT,
        codes::UI_CALL_EXECUTION_TIMEOUT,
        codes::UI_TOOL_FAILED,
        codes::UI_TOOL_NOT_FORWARDABLE,
        codes::UI_TOOL_INVALID_PARAMS,
    ] {
        assert!(!UiError::new(code, "").retryable, "{code}");
    }
    let text = UiError::new(codes::DESKTOP_NOT_RUNNING, "no desktop").tool_error_text("list_panes");
    let parsed: serde_json::Value = serde_json::from_str(&text).unwrap();
    assert_eq!(
        parsed,
        json!({"code":"DESKTOP_NOT_RUNNING","retryable":true,"mayHaveExecuted":false,"tool":"list_panes","message":"no desktop"})
    );
}

/// 两种超时必须分得开：接单窗口超时 = 确定没执行；放行后超时 = 可能已执行。
#[test]
fn timeouts_are_classified_by_whether_the_tool_may_have_run() {
    for code in [
        codes::DESKTOP_NOT_RUNNING,
        codes::DESKTOP_NOT_READY,
        codes::DESKTOP_BUSY,
        codes::UI_CALL_TIMEOUT,
        codes::UI_TOOL_NOT_FORWARDABLE,
        codes::UI_TOOL_INVALID_PARAMS,
    ] {
        assert!(UiError::new(code, "").never_executed(), "{code}");
    }
    for code in [
        codes::UI_CALL_EXECUTION_TIMEOUT,
        codes::DESKTOP_DISCONNECTED,
        codes::UI_TOOL_FAILED,
        "TAB_GONE",
    ] {
        assert!(!UiError::new(code, "").never_executed(), "{code}");
    }
    let text =
        UiError::new(codes::UI_CALL_EXECUTION_TIMEOUT, "late").tool_error_text("browser_click");
    let parsed: serde_json::Value = serde_json::from_str(&text).unwrap();
    assert_eq!(parsed["mayHaveExecuted"], true);
    assert_eq!(parsed["retryable"], false);
}

#[test]
fn snapshot_route_matches_the_daemon_client() {
    assert_eq!(ORCHESTRATOR_SNAPSHOT_PATH, "/api/orchestrator/snapshot");
}
