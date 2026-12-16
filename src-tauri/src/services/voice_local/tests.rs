use super::*;

fn wav(seconds: u32) -> Vec<u8> {
    let rate = 16_000u32;
    let data = rate * 2 * seconds;
    let mut bytes = Vec::new();
    bytes.extend_from_slice(b"RIFF");
    bytes.extend_from_slice(&(36 + data).to_le_bytes());
    bytes.extend_from_slice(b"WAVEfmt ");
    bytes.extend_from_slice(&16u32.to_le_bytes());
    bytes.extend_from_slice(&1u16.to_le_bytes());
    bytes.extend_from_slice(&1u16.to_le_bytes());
    bytes.extend_from_slice(&rate.to_le_bytes());
    bytes.extend_from_slice(&(rate * 2).to_le_bytes());
    bytes.extend_from_slice(&2u16.to_le_bytes());
    bytes.extend_from_slice(&16u16.to_le_bytes());
    bytes.extend_from_slice(b"data");
    bytes.extend_from_slice(&data.to_le_bytes());
    bytes.resize(bytes.len() + data as usize, 0);
    bytes
}

#[test]
fn reads_wav_duration() {
    assert_eq!(wav_duration_seconds(&wav(3)), Some(3.0));
    assert_eq!(
        wav_duration_seconds(b"not a wav file at all, definitely not one"),
        None
    );
}

#[test]
fn parses_sense_voice_json_line() {
    let out = "Started\n{\"lang\": \"<|zh|>\", \"emotion\": \"<|NEUTRAL|>\", \"event\": \"<|Speech|>\", \"text\": \"开饭时间早上9点。\", \"tokens\":[]}\n";
    let response = parse_output(out).expect("parsed");
    assert_eq!(response.text, "开饭时间早上9点。");
    assert_eq!(response.language.as_deref(), Some("zh"));
    assert_eq!(response.emotion.as_deref(), Some("neutral"));
    assert!(parse_output("Errors in config!").is_none());
}

#[test]
fn sense_voice_args_map_language_and_itn() {
    let args = build_args(
        ModelKind::SenseVoice,
        Path::new("/m"),
        Some("fr"),
        true,
        &[],
        3.0,
    );
    assert!(args.iter().any(|a| a == "--sense-voice-language=auto"));
    assert!(args.iter().any(|a| a == "--sense-voice-use-itn=1"));
    assert!(!args.iter().any(|a| a.starts_with("--qwen3")));
}

#[test]
fn qwen3_args_scale_tokens_and_pass_hotwords() {
    let words = vec!["CC-Panes".to_string(), "a,b".to_string()];
    let args = build_args(
        ModelKind::Qwen3Asr,
        Path::new("/m"),
        Some("zh"),
        false,
        &words,
        50.0,
    );
    assert!(args
        .iter()
        .any(|a| a == "--qwen3-asr-hotwords=CC-Panes,a b"));
    let new_tokens: u64 = args
        .iter()
        .find_map(|a| a.strip_prefix("--qwen3-asr-max-new-tokens="))
        .and_then(|v| v.parse().ok())
        .expect("new tokens");
    assert!(new_tokens >= 600, "50s of speech needs room: {new_tokens}");
}

#[test]
fn status_reports_missing_components() {
    let dir = tempfile::tempdir().expect("tempdir");
    let status = status(dir.path());
    assert_eq!(status.models.len(), LOCAL_MODELS.len());
    assert!(!status.engine_installed);
    if status.supported {
        assert!(status
            .models
            .iter()
            .all(|m| !m.installed && m.download_size > 0));
    }
}
