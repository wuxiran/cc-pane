use super::*;
use crate::models::settings::VoiceSettings;

#[test]
fn builds_dashscope_request_with_data_url() {
    let settings = VoiceSettings {
        enabled: true,
        dashscope_api_key: "sk-test".to_string(),
        region: "cn".to_string(),
        model: "qwen3-asr-flash".to_string(),
        language: Some("zh".to_string()),
        enable_itn: false,
        max_record_seconds: 60,
        ..VoiceSettings::default()
    };
    let request = VoiceTranscribeRequest {
        audio_base64: STANDARD.encode(b"audio"),
        mime_type: "audio/webm;codecs=opus".to_string(),
        language: None,
        enable_itn: Some(true),
        settings_override: None,
    };

    let body = build_dashscope_request(&settings, &request).unwrap();

    assert_eq!(body["model"], "qwen3-asr-flash");
    assert_eq!(body["stream"], false);
    assert_eq!(body["asr_options"]["language"], "zh");
    assert_eq!(body["asr_options"]["enable_itn"], true);
    assert!(body["messages"][0]["content"][0]["input_audio"]["data"]
        .as_str()
        .unwrap()
        .starts_with("data:audio/webm;codecs=opus;base64,"));
}

#[test]
fn custom_words_reach_every_provider() {
    let settings = VoiceSettings {
        dashscope_api_key: "sk-test".to_string(),
        custom_words: vec!["CC-Panes".to_string(), " Tauri ".to_string()],
        ..VoiceSettings::default()
    };
    let request = VoiceTranscribeRequest {
        audio_base64: STANDARD.encode(b"audio"),
        mime_type: "audio/wav".to_string(),
        language: None,
        enable_itn: None,
        settings_override: None,
    };

    let dashscope = build_dashscope_request(&settings, &request).unwrap();
    assert_eq!(dashscope["messages"][0]["role"], "system");
    assert_eq!(
        dashscope["messages"][0]["content"][0]["text"],
        "CC-Panes、Tauri"
    );
    assert_eq!(dashscope["messages"][1]["role"], "user");

    let mimo = build_mimo_request(&settings, &request).unwrap();
    assert!(mimo["messages"][1]["content"][1]["text"]
        .as_str()
        .unwrap()
        .ends_with("CC-Panes、Tauri"));

    assert_eq!(custom_words_hint(&VoiceSettings::default()), None);
}

#[test]
fn builds_mimo_request_with_audio_and_prompt() {
    let settings = VoiceSettings {
        provider: "mimo".to_string(),
        enabled: true,
        mimo_api_key: "mimo-test".to_string(),
        mimo_model: "mimo-v2.5".to_string(),
        language: Some("en".to_string()),
        ..VoiceSettings::default()
    };
    let request = VoiceTranscribeRequest {
        audio_base64: STANDARD.encode(b"audio"),
        mime_type: "audio/wav".to_string(),
        language: None,
        enable_itn: None,
        settings_override: None,
    };

    let body = build_mimo_request(&settings, &request).unwrap();

    assert_eq!(body["model"], "mimo-v2.5");
    assert_eq!(body["stream"], false);
    assert_eq!(body["max_completion_tokens"], 2048);
    assert_eq!(
        body["messages"][1]["content"][1]["text"],
        "Transcribe this English audio exactly. Return only the transcript text."
    );
    assert!(body["messages"][1]["content"][0]["input_audio"]["data"]
        .as_str()
        .unwrap()
        .starts_with("data:audio/wav;base64,"));
}

#[test]
fn parses_string_content_response() {
    let response = json!({
        "choices": [{
            "message": {
                "content": "你好 CC-Panes",
                "annotations": [{ "type": "audio_info", "language": "zh", "emotion": "neutral" }]
            }
        }]
    });

    let parsed = parse_transcribe_response(&response).unwrap();

    assert_eq!(parsed.text, "你好 CC-Panes");
    assert_eq!(parsed.language.as_deref(), Some("zh"));
    assert_eq!(parsed.emotion.as_deref(), Some("neutral"));
}

#[test]
fn parses_reasoning_content_response() {
    let response = json!({
        "choices": [{
            "message": {
                "content": "",
                "reasoning_content": "Good morning."
            }
        }]
    });

    let parsed = parse_transcribe_response(&response).unwrap();

    assert_eq!(parsed.text, "Good morning.");
}

#[test]
fn parses_array_content_response() {
    let response = json!({
        "choices": [{
            "message": {
                "content": [{ "type": "text", "text": "hello " }, { "text": "world" }]
            }
        }]
    });

    let parsed = parse_transcribe_response(&response).unwrap();

    assert_eq!(parsed.text, "hello world");
}

#[test]
fn rejects_non_audio_mime_type() {
    let err = normalize_mime_type("video/webm").unwrap_err();
    assert!(err
        .to_string()
        .contains("Unsupported voice input MIME type"));
}

#[test]
fn builds_custom_endpoint_variants() {
    assert_eq!(
        custom_endpoint("http://127.0.0.1:8080/v1"),
        "http://127.0.0.1:8080/v1/audio/transcriptions"
    );
    assert_eq!(
        custom_endpoint("http://127.0.0.1:8080/v1/"),
        "http://127.0.0.1:8080/v1/audio/transcriptions"
    );
    assert_eq!(
        custom_endpoint("https://api.groq.com/openai/v1/audio/transcriptions"),
        "https://api.groq.com/openai/v1/audio/transcriptions"
    );
}

#[test]
fn builds_custom_form_with_empty_api_key() {
    let settings = VoiceSettings {
        provider: "custom".to_string(),
        enabled: true,
        custom_api_key: String::new(),
        custom_model: "whisper-1".to_string(),
        language: Some("zh".to_string()),
        ..VoiceSettings::default()
    };
    let request = VoiceTranscribeRequest {
        audio_base64: STANDARD.encode(b"audio"),
        mime_type: "audio/webm;codecs=opus".to_string(),
        language: None,
        enable_itn: None,
        settings_override: None,
    };

    // 空 apiKey 不报错——multipart Form 不可内省，构造成功即视为通过
    build_custom_form(&settings, &request).unwrap();
}

#[test]
fn maps_mime_to_file_name() {
    assert_eq!(file_name_for_mime("audio/webm"), "audio.webm");
    assert_eq!(file_name_for_mime("audio/wav"), "audio.wav");
    assert_eq!(file_name_for_mime("audio/mp4"), "audio.mp4");
    assert_eq!(file_name_for_mime("audio/ogg"), "audio.ogg");
    assert_eq!(file_name_for_mime("audio/mpeg"), "audio.mp3");
}

#[test]
fn parses_custom_json_response() {
    let parsed = parse_custom_response(&json!({ "text": "hello whisper" })).unwrap();
    assert_eq!(parsed.text, "hello whisper");
    assert_eq!(parsed.language, None);
}

#[test]
fn parses_custom_verbose_json_response() {
    let parsed = parse_custom_response(&json!({
        "task": "transcribe",
        "text": "你好",
        "language": "zh",
        "duration": 1.5
    }))
    .unwrap();
    assert_eq!(parsed.text, "你好");
    assert_eq!(parsed.language.as_deref(), Some("zh"));
    assert_eq!(parsed.duration, Some(1.5));
}

#[test]
fn rejects_empty_custom_transcript() {
    let err = parse_custom_response(&json!({ "text": "  " })).unwrap_err();
    assert!(err.to_string().contains("empty transcript"));
}

#[test]
fn rejects_oversized_encoded_audio_payload() {
    let audio_base64 = "a".repeat(MAX_COMPATIBLE_AUDIO_PAYLOAD_BYTES + 1);

    let err = validate_base64_audio(&audio_base64).unwrap_err();

    assert!(err.to_string().contains("Audio payload is too large"));
}
