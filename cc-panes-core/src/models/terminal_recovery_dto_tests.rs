use super::*;

fn checkpoint(epoch: u64) -> TerminalCheckpoint {
    TerminalCheckpoint {
        checkpoint_epoch: epoch,
        anchor_seq: 17,
        snapshot_ansi: "screen".into(),
        buffer_mode: TerminalBufferMode::Normal,
        cols: 80,
        rows: 24,
        checkpointed_at_ms: 1,
    }
}

#[test]
fn ipc_roundtrip_preserves_real_epochs_and_daemon_numeric_protocol() {
    for value in [0, 117232978312953918, 117232978312953919, u64::MAX] {
        let wire = serde_json::to_value(CheckpointDto::from(checkpoint(value))).unwrap();
        assert_eq!(wire["checkpointEpoch"], value.to_string());
        let returned: CheckpointDto = serde_json::from_value(wire).unwrap();
        let daemon = serde_json::to_value(TerminalCheckpoint::from(returned)).unwrap();
        assert_eq!(daemon["checkpointEpoch"].as_u64(), Some(value));
    }
}

#[test]
fn rejects_rounded_numbers_and_noncanonical_decimal_values() {
    for bad in serde_json::json!([
        117232978312953920_u64,
        -1,
        1.5,
        "01",
        "-1",
        "",
        " 7",
        "18446744073709551616"
    ])
    .as_array()
    .unwrap()
    {
        let mut wire = serde_json::to_value(CheckpointDto::from(checkpoint(7))).unwrap();
        wire["checkpointEpoch"] = bad.clone();
        assert!(
            serde_json::from_value::<CheckpointDto>(wire).is_err(),
            "{bad}"
        );
    }
}

#[test]
fn recovery_stringifies_both_epoch_fields() {
    let cp = checkpoint(117232978312953918);
    let snapshot = RecoverySnapshotDto::from(TerminalRecoverySnapshot {
        checkpoint_epoch: cp.checkpoint_epoch,
        checkpoint: Some(cp),
        delta: String::new(),
        buffer_mode: TerminalBufferMode::Normal,
        end_seq: 17,
        delta_geometry: None,
        delta_resizes: Vec::new(),
    });
    let wire = serde_json::to_value(snapshot).unwrap();
    assert_eq!(wire["checkpointEpoch"], "117232978312953918");
    assert_eq!(
        wire["checkpoint"]["checkpointEpoch"],
        wire["checkpointEpoch"]
    );
}
