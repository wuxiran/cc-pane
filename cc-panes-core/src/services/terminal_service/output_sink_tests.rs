use super::*;
use serde_json::Value;
use std::sync::Mutex;

/// 记录 emit 调用；`fail` 为真时模拟 emit 失败（例如 webview 恢复期挂起）。
#[derive(Default)]
struct RecordingEmitter {
    events: Mutex<Vec<(String, Value)>>,
    fail: bool,
}

impl EventEmitter for RecordingEmitter {
    fn emit(&self, event: &str, payload: Value) -> anyhow::Result<()> {
        self.events
            .lock()
            .unwrap()
            .push((event.to_string(), payload));
        if self.fail {
            anyhow::bail!("emit suspended");
        }
        Ok(())
    }
}

fn sink_with(emitter: &Arc<RecordingEmitter>) -> EventEmitterSink {
    EventEmitterSink::new(emitter.clone() as Arc<dyn EventEmitter>)
}

fn single_event(emitter: &RecordingEmitter) -> (String, String) {
    let events = emitter.events.lock().unwrap();
    assert_eq!(events.len(), 1, "expected exactly one emit");
    let (name, payload) = &events[0];
    (name.clone(), serde_json::to_string(payload).unwrap())
}

/// 重构前 output_batcher 的原始写法，用来逐字节对照。
fn legacy_output_payload(
    sid: &str,
    data: &str,
    end_seq: Option<u64>,
    geometry: Option<TerminalGeometry>,
) -> Value {
    serde_json::to_value(&TerminalOutput {
        session_id: sid.to_string(),
        data: data.to_string(),
        end_seq,
        geometry,
    })
    .unwrap_or_default()
}

#[test]
fn deliver_without_seq_or_geometry_matches_legacy_payload() {
    let emitter = Arc::new(RecordingEmitter::default());
    assert!(sink_with(&emitter).deliver("s-1", "hello\r\n", None, None));

    let (name, payload) = single_event(&emitter);
    assert_eq!(name, "terminal-output");
    assert_eq!(payload, r#"{"data":"hello\r\n","sessionId":"s-1"}"#);
    assert_eq!(
        payload,
        serde_json::to_string(&legacy_output_payload("s-1", "hello\r\n", None, None)).unwrap()
    );
}

#[test]
fn deliver_with_seq_and_geometry_matches_legacy_payload() {
    let emitter = Arc::new(RecordingEmitter::default());
    let geom = TerminalGeometry {
        cols: 120,
        rows: 40,
    };
    assert!(sink_with(&emitter).deliver("s-2", "\x1b[0m", Some(42), Some(geom)));

    let (name, payload) = single_event(&emitter);
    assert_eq!(name, "terminal-output");
    assert_eq!(
        payload,
        r#"{"data":"\u001b[0m","endSeq":42,"geometry":{"cols":120,"rows":40},"sessionId":"s-2"}"#
    );
    assert_eq!(
        payload,
        serde_json::to_string(&legacy_output_payload(
            "s-2",
            "\x1b[0m",
            Some(42),
            Some(geom)
        ))
        .unwrap()
    );
}

#[test]
fn deliver_reports_false_when_emit_fails() {
    // B-5：emit 失败的批不能计入 in-flight，所以 deliver 必须如实回 false。
    let emitter = Arc::new(RecordingEmitter {
        fail: true,
        ..Default::default()
    });
    assert!(!sink_with(&emitter).deliver("s-3", "x", Some(1), None));
    assert_eq!(emitter.events.lock().unwrap().len(), 1);
}

#[test]
fn desync_matches_legacy_payload() {
    let emitter = Arc::new(RecordingEmitter::default());
    sink_with(&emitter).desync("s-4");

    let (name, payload) = single_event(&emitter);
    assert_eq!(name, "terminal-desync");
    assert_eq!(payload, r#"{"sessionId":"s-4"}"#);
    assert_eq!(
        payload,
        serde_json::to_string(&serde_json::json!({ "sessionId": "s-4" })).unwrap()
    );
}

#[test]
fn desync_swallows_emit_errors() {
    let emitter = Arc::new(RecordingEmitter {
        fail: true,
        ..Default::default()
    });
    sink_with(&emitter).desync("s-5");
    assert_eq!(emitter.events.lock().unwrap().len(), 1);
}

#[test]
fn exited_matches_legacy_payload() {
    let emitter = Arc::new(RecordingEmitter::default());
    sink_with(&emitter).exited("s-6", Some(3));

    let (name, payload) = single_event(&emitter);
    assert_eq!(name, "terminal-exit");
    assert_eq!(payload, r#"{"exitCode":3,"sessionId":"s-6"}"#);
    let legacy = serde_json::to_value(&TerminalExit {
        session_id: "s-6".to_string(),
        exit_code: 3,
    })
    .unwrap_or_default();
    assert_eq!(payload, serde_json::to_string(&legacy).unwrap());
}

#[test]
fn exited_without_code_reports_minus_one_like_exit_waiter() {
    // exit_waiter: `waited_exit_code.unwrap_or(-1)`
    let emitter = Arc::new(RecordingEmitter::default());
    sink_with(&emitter).exited("s-7", None);

    let (_, payload) = single_event(&emitter);
    assert_eq!(payload, r#"{"exitCode":-1,"sessionId":"s-7"}"#);
}
