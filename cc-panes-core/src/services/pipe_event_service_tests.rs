use super::*;
use parking_lot::Mutex;
use serde_json::Value;

#[derive(Default)]
struct RecordingEmitter(Mutex<Vec<(String, Value)>>);

impl EventEmitter for RecordingEmitter {
    fn emit(&self, event: &str, payload: Value) -> anyhow::Result<()> {
        self.0.lock().push((event.to_string(), payload));
        Ok(())
    }
}

#[test]
fn serializes_contract_and_monotonic_sequence() {
    let emitter = Arc::new(RecordingEmitter::default());
    let service = PipeEventService::new(emitter.clone());
    let first = service.emit(PipeEventRequest::new(
        "c",
        "ws",
        PipeEventKind::Message,
        PipeEventPhase::Queued,
    ));
    let second = service.emit(PipeEventRequest::new(
        "c",
        "ws",
        PipeEventKind::Message,
        PipeEventPhase::Delivered,
    ));
    assert_eq!(first.schema_version, 1);
    assert_eq!(first.sequence + 1, second.sequence);
    assert_eq!(first.correlation_id, second.correlation_id);
    let events = emitter.0.lock();
    assert_eq!(events[0].0, ORCHESTRATION_PIPE_EVENT);
    assert_eq!(events[0].1["phase"], "queued");
    assert_eq!(events[1].1["phase"], "delivered");
    assert!(events[0].1.get("createdAt").is_some());
}

#[test]
fn serializes_flowing_phase_without_collapsing_it_to_running() {
    let emitter = Arc::new(RecordingEmitter::default());
    let service = PipeEventService::new(emitter.clone());
    service.emit(PipeEventRequest::new(
        "c",
        "ws",
        PipeEventKind::Dispatch,
        PipeEventPhase::Flowing,
    ));
    assert_eq!(emitter.0.lock()[0].1["phase"], "flowing");
}
