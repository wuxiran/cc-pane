#[tokio::test]
#[ignore]
async fn transcribes_with_installed_models() {
    let root = std::path::PathBuf::from(std::env::var("CC_VOICE_LOCAL_ROOT").expect("root"));
    let wav = std::fs::read(std::env::var("CC_VOICE_LOCAL_WAV").expect("wav")).expect("read wav");
    for model in ["sense-voice", "qwen3-asr"] {
        let settings = crate::models::settings::VoiceSettings {
            provider: "local".into(),
            local_model: model.into(),
            custom_words: vec!["CC-Panes".into()],
            ..Default::default()
        };
        let response = super::transcribe(&root, &settings, &wav, Some("zh"), true)
            .await
            .expect("transcribe");
        println!("{model}: {response:?}");
        assert!(!response.text.is_empty());
    }
}

/// 真下载：CC_VOICE_LOCAL_INSTALL_ROOT 为空目录，装 SenseVoice（约 180MB）。
#[tokio::test(flavor = "multi_thread")]
#[ignore]
async fn installs_sense_voice_from_release() {
    let root =
        std::path::PathBuf::from(std::env::var("CC_VOICE_LOCAL_INSTALL_ROOT").expect("root"));
    let model = super::resolve_model("sense-voice").expect("model");
    super::install::start(root.clone(), model, reqwest::Client::new()).expect("start");
    loop {
        tokio::time::sleep(std::time::Duration::from_millis(500)).await;
        let progress = super::install::current_progress().expect("progress");
        if !progress.active() {
            assert_eq!(progress.stage, "done", "{progress:?}");
            break;
        }
    }
    let status = super::status(&root);
    assert!(status.engine_installed);
    assert!(status
        .models
        .iter()
        .any(|m| m.id == "sense-voice" && m.installed));
    assert!(!root
        .join("downloads")
        .read_dir()
        .expect("downloads")
        .any(|_| true));
}
