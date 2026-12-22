use super::terminal::DEFAULT_TERMINAL_FONT_SIZE;
use super::*;

/// 隐私开关全部默认关闭，Dev 构建也一样；老配置没有这一节时读进来也是关的。
#[test]
fn privacy_switches_default_off_in_every_build() {
    let defaults = AppSettings::default().privacy;
    assert!(!defaults.channel_purity);
    assert!(!defaults.disable_telemetry);
    assert!(!defaults.hide_accounts);
    assert!(!defaults.redact_gateway);
    let missing_section: AppSettings = toml::from_str("").expect("empty config parses");
    assert_eq!(missing_section.privacy, PrivacySettings::default());
    let enabled: AppSettings =
        toml::from_str("[privacy]\nchannelPurity = true\n").expect("privacy parses");
    assert!(enabled.privacy.channel_purity);
    assert!(!enabled.privacy.disable_telemetry);
    let both: AppSettings =
        toml::from_str("[privacy]\ndisableTelemetry = true\nhideAccounts = true\n")
            .expect("privacy parses");
    assert!(both.privacy.disable_telemetry);
    assert!(both.privacy.hide_accounts);
    assert!(!enabled.privacy.redact_gateway, "missing key stays off");
    let gateway: AppSettings =
        toml::from_str("[privacy]\nredactGateway = true\n").expect("privacy parses");
    assert!(gateway.privacy.redact_gateway);
}

/// 实验功能默认值跟随 Dev/Release 隔离：debug 全开、release 全关；老配置缺
/// 整节或缺单键时都按此回落（字段级 default 与结构体 Default 同口径）。
#[test]
fn experimental_defaults_follow_debug_assertions() {
    let expected = cfg!(debug_assertions);
    let defaults = ExperimentalSettings::default();
    assert_eq!(defaults.skill_market, expected);

    let missing_section: AppSettings = toml::from_str("").expect("empty config parses");
    assert_eq!(missing_section.experimental.skill_market, expected);

    let partial: AppSettings =
        toml::from_str("[experimental]\nskillMarket = false\n").expect("partial parses");
    assert!(!partial.experimental.skill_market);
}

/// 已下线的实验开关（短剧制作台 / 资料空间）仍可能留在老 config.toml 与前端
/// 回写的 JSON 里：必须照常加载，其余开关不受影响。
#[test]
fn experimental_settings_ignore_removed_flags() {
    let from_toml: AppSettings = toml::from_str(
        "[experimental]\ndramaStudio = true\nskillMarket = true\nlibrarySpace = true\n",
    )
    .expect("legacy toml with removed flags parses");
    assert!(from_toml.experimental.skill_market);

    let from_json: ExperimentalSettings =
        serde_json::from_str(r#"{"dramaStudio":true,"skillMarket":false,"librarySpace":true}"#)
            .expect("legacy json with removed flags parses");
    assert!(!from_json.skill_market);

    let serialized = serde_json::to_string(&from_json).expect("serializes");
    assert!(!serialized.contains("dramaStudio"));
    assert!(!serialized.contains("librarySpace"));
}

#[test]
fn theme_shape_defaults_for_legacy_config() {
    let settings: ThemeSettings =
        toml::from_str("mode = \"deep-ink\"").expect("parse legacy theme settings");

    assert_eq!(settings.shape, "soft");
}

#[test]
fn theme_shape_preserves_all_supported_values() {
    for shape in ["soft", "slab", "sharp", "glass", "panel", "carbon"] {
        let mut settings: ThemeSettings =
            toml::from_str(&format!("mode = \"deep-ink\"\nshape = \"{shape}\""))
                .expect("parse supported theme shape");

        settings.merge_missing_defaults();
        assert_eq!(settings.shape, shape);
    }
}

#[test]
fn theme_shape_normalizes_invalid_persisted_values() {
    let mut settings: ThemeSettings =
        toml::from_str("mode = \"deep-ink\"\nshape = \"glass; color: red\"")
            .expect("parse untrusted theme shape");

    settings.merge_missing_defaults();
    assert_eq!(settings.shape, "soft");
}

#[test]
fn legacy_terminal_toml_without_newer_keys_falls_back_to_defaults() {
    // 老 config.toml 只含早期五个键：后加的字段逐个回落默认，不能整段失败。
    let toml_str = r#"
            fontSize = 15
            fontFamily = "monospace"
            cursorStyle = "block"
            cursorBlink = false
            scrollback = 20000
        "#;
    let settings: TerminalSettings = toml::from_str(toml_str).expect("parse legacy config");
    // daemon 孤儿 TTL：回落默认 24h；禁用开关默认关闭。
    assert_eq!(
        settings.daemon_orphan_ttl_minutes,
        DEFAULT_DAEMON_ORPHAN_TTL_MINUTES
    );
    assert!(!settings.daemon_orphan_reaper_disabled);
    assert!(settings.show_context_usage);
    assert!(settings.show_status_bar);
    assert!(settings.task_queue_enabled);
    assert!(settings.path_links_enabled);
    assert!(!settings.inline_images_enabled);
    assert!(!TerminalSettings::default().inline_images_enabled);
}

#[test]
fn terminal_settings_enable_auto_adoption_by_default() {
    assert!(TerminalSettings::default().auto_adopt_daemon_sessions);
    assert!(TerminalSettings::default().show_context_usage);
    assert!(!TerminalSettings::default().auto_trust_registered_projects);
    assert!(TerminalSettings::default().show_status_bar);
    assert!(TerminalSettings::default().path_links_enabled);
}

#[test]
fn invalid_task_queue_enabled_only_normalizes_that_field() {
    let settings: TerminalSettings = toml::from_str(
        r#"
            fontSize = 17
            fontFamily = "preserved"
            cursorStyle = "bar"
            cursorBlink = true
            scrollback = 32100
            taskQueueEnabled = "yes"
        "#,
    )
    .expect("invalid queue toggle should not reject terminal settings");

    assert!(settings.task_queue_enabled);
    assert_eq!(settings.font_size, 17);
    assert_eq!(settings.font_family, "preserved");
    assert_eq!(settings.cursor_style, "bar");
    assert!(settings.cursor_blink);
    assert_eq!(settings.scrollback, 32100);
}

#[test]
fn orchestrator_settings_without_mcp_yolo_permission_defaults_to_false() {
    let settings: OrchestratorSettings =
        toml::from_str("bindMode = \"auto\"").expect("parse legacy orchestrator settings");

    assert!(!settings.allow_mcp_yolo_profiles);
    assert!(!OrchestratorSettings::default().allow_mcp_yolo_profiles);
}

/// 老 config.toml 没有 `[performance]` 节：整节回落默认；有节但越界：经 AppSettings
/// 的 merge 链钳位（而非丢弃）。
#[test]
fn app_settings_without_performance_section_loads_and_clamps() {
    let legacy: AppSettings =
        toml::from_str("[experimental]\nskillMarket = false\n").expect("legacy config parses");
    assert_eq!(legacy.performance, PerformanceSettings::default());

    let mut out_of_range: AppSettings =
        toml::from_str("[performance]\nparkedTerminalLimit = 99\nheavyGateTimeoutSecs = 1\n")
            .expect("parses");
    out_of_range.merge_missing_defaults();
    assert_eq!(out_of_range.performance.parked_terminal_limit, 12);
    assert_eq!(out_of_range.performance.heavy_gate_timeout_secs, 10);
}

#[test]
fn merge_missing_defaults_clamps_orphan_ttl_to_seven_days() {
    let mut settings = TerminalSettings {
        daemon_orphan_ttl_minutes: MAX_DAEMON_ORPHAN_TTL_MINUTES + 1,
        ..TerminalSettings::default()
    };
    settings.merge_missing_defaults();
    assert_eq!(
        settings.daemon_orphan_ttl_minutes,
        MAX_DAEMON_ORPHAN_TTL_MINUTES
    );
}

#[test]
fn merge_missing_defaults_migrates_legacy_zero_ttl_to_default() {
    // 旧默认 0 =“永不过期”已废弃：无法区分显式 0 与旧默认落盘的 0，
    // 一律升为默认 TTL；永不回收由 daemon_orphan_reaper_disabled 表达。
    let mut zero = TerminalSettings {
        daemon_orphan_ttl_minutes: 0,
        ..TerminalSettings::default()
    };
    zero.merge_missing_defaults();
    assert_eq!(
        zero.daemon_orphan_ttl_minutes,
        DEFAULT_DAEMON_ORPHAN_TTL_MINUTES
    );
}

#[test]
fn merge_missing_defaults_preserves_reaper_disabled_flag() {
    let mut settings = TerminalSettings {
        daemon_orphan_reaper_disabled: true,
        daemon_orphan_ttl_minutes: 0,
        ..TerminalSettings::default()
    };
    settings.merge_missing_defaults();
    // 禁用开关保留；TTL 仍被迁移但不影响禁用语义（reaper 先查开关）
    assert!(settings.daemon_orphan_reaper_disabled);
    assert_eq!(
        settings.daemon_orphan_ttl_minutes,
        DEFAULT_DAEMON_ORPHAN_TTL_MINUTES
    );
}

#[test]
fn shortcut_defaults_include_pane_focus_bindings() {
    let bindings = ShortcutSettings::default().bindings;

    assert_eq!(
        bindings.get("focus-pane-left"),
        Some(&"Ctrl+Alt+Left".to_string())
    );
    assert_eq!(
        bindings.get("focus-pane-right"),
        Some(&"Ctrl+Alt+Right".to_string())
    );
    assert_eq!(
        bindings.get("focus-pane-up"),
        Some(&"Ctrl+Alt+Up".to_string())
    );
    assert_eq!(
        bindings.get("focus-pane-down"),
        Some(&"Ctrl+Alt+Down".to_string())
    );
    assert_eq!(bindings.get("voice-input"), Some(&"Ctrl+Alt+M".to_string()));
    assert_eq!(
        bindings.get("toggle-layouts"),
        Some(&"Ctrl+Alt+L".to_string())
    );
    assert_eq!(bindings.get("switch-layout-1"), Some(&"Alt+1".to_string()));
    assert_eq!(bindings.get("switch-layout-9"), Some(&"Alt+9".to_string()));
    assert_eq!(
        bindings.get("terminal-zoom-in"),
        Some(&"Ctrl+=".to_string())
    );
    assert_eq!(
        bindings.get("terminal-zoom-out"),
        Some(&"Ctrl+-".to_string())
    );
    assert_eq!(
        bindings.get("terminal-zoom-reset"),
        Some(&"Ctrl+0".to_string())
    );
}

#[test]
fn merge_missing_defaults_adds_switch_layout_bindings_for_legacy_settings() {
    let mut settings = ShortcutSettings {
        bindings: HashMap::from([("toggle-sidebar".to_string(), "Ctrl+B".to_string())]),
    };

    settings.merge_missing_defaults();

    assert_eq!(
        settings.bindings.get("switch-layout-3"),
        Some(&"Alt+3".to_string())
    );
}

#[test]
fn merge_missing_defaults_removes_retired_mini_mode_binding() {
    assert!(!ShortcutSettings::default()
        .bindings
        .contains_key("toggle-mini-mode"));

    let mut settings = ShortcutSettings {
        bindings: HashMap::from([
            ("toggle-sidebar".to_string(), "Ctrl+B".to_string()),
            ("toggle-mini-mode".to_string(), "Ctrl+M".to_string()),
        ]),
    };

    settings.merge_missing_defaults();

    assert!(!settings.bindings.contains_key("toggle-mini-mode"));
    assert_eq!(
        settings.bindings.get("toggle-sidebar"),
        Some(&"Ctrl+B".to_string())
    );
}

#[test]
fn merge_missing_defaults_preserves_existing_overrides() {
    let mut settings = ShortcutSettings {
        bindings: HashMap::from([("focus-pane-left".to_string(), "Ctrl+Shift+H".to_string())]),
    };

    settings.merge_missing_defaults();

    assert_eq!(
        settings.bindings.get("focus-pane-left"),
        Some(&"Ctrl+Shift+H".to_string())
    );
    assert_eq!(
        settings.bindings.get("focus-pane-right"),
        Some(&"Ctrl+Alt+Right".to_string())
    );
}

#[test]
fn merge_missing_defaults_does_not_create_binding_conflicts() {
    let mut settings = ShortcutSettings {
        bindings: HashMap::from([("custom-action".to_string(), "Ctrl+Alt+Left".to_string())]),
    };

    settings.merge_missing_defaults();

    assert_eq!(
        settings.bindings.get("custom-action"),
        Some(&"Ctrl+Alt+Left".to_string())
    );
    assert!(!settings.bindings.contains_key("focus-pane-left"));
    assert_eq!(
        settings.bindings.get("focus-pane-right"),
        Some(&"Ctrl+Alt+Right".to_string())
    );
}

#[test]
fn merge_missing_defaults_allows_context_disjoint_ctrl_minus_bindings() {
    let mut settings = ShortcutSettings {
        bindings: HashMap::from([("split-down".to_string(), "Ctrl+-".to_string())]),
    };

    settings.merge_missing_defaults();

    assert_eq!(
        settings.bindings.get("split-down"),
        Some(&"Ctrl+-".to_string())
    );
    assert_eq!(
        settings.bindings.get("terminal-zoom-out"),
        Some(&"Ctrl+-".to_string())
    );
}

#[test]
fn terminal_merge_missing_defaults_preserves_existing_scrollback() {
    use crate::constants::terminal::{LEGACY_DEFAULT_SCROLLBACK, PREVIOUS_DEFAULT_SCROLLBACK};
    // 历次默认值与用户自定义值都不能被 merge 改写。
    for scrollback in [
        LEGACY_DEFAULT_SCROLLBACK,
        5_000,
        PREVIOUS_DEFAULT_SCROLLBACK,
    ] {
        let mut settings = TerminalSettings {
            scrollback,
            ..Default::default()
        };

        settings.merge_missing_defaults();

        assert_eq!(settings.scrollback, scrollback);
    }
}

/// 旧 config.toml 里没有这两个键，反序列化必须补默认而不是整段失败。
#[test]
fn terminal_settings_deserialize_without_resource_keys() {
    let settings: TerminalSettings =
        toml::from_str("fontSize = 14\nfontFamily = \"Consolas\"\ncursorStyle = \"block\"\ncursorBlink = false\nscrollback = 20000\n")
            .expect("legacy config without resource policy keys must still parse");

    assert!(settings.lower_session_priority, "默认应降优先级");
    assert_eq!(settings.session_cpu_weight, None);
}

#[test]
fn keep_awake_defaults_on_for_legacy_config() {
    let settings: TerminalSettings = toml::from_str("fontSize = 14\nfontFamily = \"Consolas\"\ncursorStyle = \"block\"\ncursorBlink = false\nscrollback = 20000\n")
        .expect("legacy config without keepAwakeWhileWorking must still parse");
    assert!(settings.keep_awake_while_working);
    assert!(TerminalSettings::default().keep_awake_while_working);
}

#[test]
fn terminal_settings_clamp_out_of_range_cpu_weight() {
    // 手改过 config.toml 的用户写了越界值，不该因此丢掉整项设置。
    let mut settings = TerminalSettings {
        session_cpu_weight: Some(200),
        ..TerminalSettings::default()
    };
    settings.merge_missing_defaults();
    assert_eq!(
        settings.session_cpu_weight,
        Some(crate::models::resource_policy::CPU_WEIGHT_MAX)
    );
}

#[test]
fn terminal_settings_resource_policy_reflects_toggle() {
    let mut settings = TerminalSettings::default();
    assert!(settings.resource_policy().lower_priority);

    settings.lower_session_priority = false;
    let policy = settings.resource_policy();
    assert!(!policy.lower_priority);
    assert!(policy.is_noop(), "关掉开关后应完全不干预");
}

#[test]
fn terminal_merge_missing_defaults_resets_invalid_renderer_mode() {
    let mut settings = TerminalSettings {
        renderer_mode: "unknown".to_string(),
        ..Default::default()
    };

    settings.merge_missing_defaults();

    assert_eq!(settings.renderer_mode, "auto");
}

#[test]
fn terminal_engine_defaults_to_xterm_and_keeps_ghostty() {
    assert_eq!(TerminalSettings::default().terminal_engine, "xterm");

    // 旧配置没有该字段：serde 默认 xterm。
    let mut value = serde_json::to_value(TerminalSettings::default()).expect("serialize");
    value
        .as_object_mut()
        .expect("object")
        .remove("terminalEngine");
    let legacy: TerminalSettings = serde_json::from_value(value).expect("deserialize legacy");
    assert_eq!(legacy.terminal_engine, "xterm");

    let mut ghostty = TerminalSettings {
        terminal_engine: "ghostty".to_string(),
        ..Default::default()
    };
    ghostty.merge_missing_defaults();
    assert_eq!(ghostty.terminal_engine, "ghostty");

    let mut unknown = TerminalSettings {
        terminal_engine: "kitty".to_string(),
        ..Default::default()
    };
    unknown.merge_missing_defaults();
    assert_eq!(unknown.terminal_engine, "xterm");
}

#[test]
fn terminal_merge_missing_defaults_sanitizes_cli_buffer_modes() {
    let mut settings = TerminalSettings::default();
    let mut modes = std::collections::HashMap::new();
    modes.insert("claude".to_string(), "native".to_string());
    modes.insert("codex".to_string(), "bogus".to_string());
    settings.cli_buffer_modes = Some(modes);

    settings.merge_missing_defaults();

    let kept = settings
        .cli_buffer_modes
        .expect("valid entries should survive");
    assert_eq!(kept.get("claude").map(String::as_str), Some("native"));
    assert!(
        !kept.contains_key("codex"),
        "invalid value should be dropped"
    );

    // 全部无效 → 退化为 None，不给 config.toml 留空表。
    let mut settings = TerminalSettings::default();
    let mut modes = std::collections::HashMap::new();
    modes.insert("codex".to_string(), "bogus".to_string());
    settings.cli_buffer_modes = Some(modes);
    settings.merge_missing_defaults();
    assert!(settings.cli_buffer_modes.is_none());
}

#[test]
fn terminal_merge_missing_defaults_normalizes_appearance_values() {
    let mut settings = TerminalSettings {
        font_size: 5,
        theme_mode: "unknown".to_string(),
        ..Default::default()
    };

    settings.merge_missing_defaults();

    assert_eq!(settings.font_size, DEFAULT_TERMINAL_FONT_SIZE);
    assert_eq!(settings.theme_mode, "followApp");
}

#[test]
fn ccchan_merge_missing_defaults_normalizes_pet_size_and_pet_id() {
    let mut settings = CCChanSettings::default();
    assert!(settings.active_bot_id.is_none());
    assert_eq!(settings.pet_size, 120.0);
    assert_eq!(settings.default_pet_id, "homie");

    settings.pet_size = 10.0;
    settings.default_pet_id = "  ".to_string();
    settings.merge_missing_defaults();
    assert_eq!(settings.pet_size, 120.0);
    assert_eq!(settings.default_pet_id, "homie");

    settings.pet_size = f64::NAN;
    settings.merge_missing_defaults();
    assert_eq!(settings.pet_size, 120.0);

    settings.pet_size = 240.0;
    settings.merge_missing_defaults();
    assert_eq!(settings.pet_size, 240.0);
}

#[test]
fn ccchan_settings_deserializes_legacy_config_without_new_fields() {
    // 旧配置里已删除的字段（aiEngine / soundEnabled / wanderEnabled）必须被忽略，
    // 而不是让整份设置反序列化失败。
    let settings: CCChanSettings = serde_json::from_str(
        r#"{"aiEngine":"codex","soundEnabled":false,"wanderEnabled":true,"defaultPetId":"doro.codex-pet","windowX":10.0,"windowY":20.0}"#,
    )
    .expect("legacy ccchan settings");
    assert_eq!(settings.pet_size, 120.0);
    assert_eq!(settings.default_pet_id, "doro.codex-pet");
    assert!(!settings.window_pos_physical);
    assert!(settings.active_bot_id.is_none());
    assert_eq!(settings.appearance, CCChanAppearance::Pet);
    assert_eq!(settings.orb_sort, CCChanOrbSort::Recent);
    assert!(!settings.orb_hover_switch);
    let json = serde_json::to_value(&settings).unwrap();
    assert_eq!(json["appearance"], "pet");
    assert_eq!(json["orbSort"], "recent");
    assert!(json.get("aiEngine").is_none());
    assert!(json.get("wanderEnabled").is_none());
    let toml_settings: CCChanSettings =
        toml::from_str("aiEngine = \"claude\"\nsoundEnabled = true\nactiveBotId = \" b1 \"\n")
            .expect("legacy toml ccchan settings");
    let mut toml_settings = toml_settings;
    toml_settings.merge_missing_defaults();
    assert_eq!(toml_settings.active_bot_id.as_deref(), Some("b1"));
}

#[test]
fn ccchan_settings_round_trips_orb_appearance() {
    let settings: CCChanSettings = serde_json::from_str(
        r#"{"appearance":"orb","orbSort":"attention","orbHoverSwitch":false}"#,
    )
    .expect("orb ccchan settings");
    assert_eq!(settings.appearance, CCChanAppearance::Orb);
    assert_eq!(settings.orb_sort, CCChanOrbSort::Attention);
    assert!(!settings.orb_hover_switch);
    let toml_text = toml::to_string(&settings).expect("serialize toml");
    let back: CCChanSettings = toml::from_str(&toml_text).expect("toml round trip");
    assert_eq!(back.appearance, CCChanAppearance::Orb);
}

#[test]
fn voice_settings_deserializes_legacy_config_without_new_fields() {
    let settings: VoiceSettings =
        serde_json::from_str(r#"{"provider":"mimo","enabled":true}"#).expect("legacy voice");
    assert!(settings.microphones.is_empty());
    assert!(settings.custom_words.is_empty());
    assert!(settings.remove_filler_words);
}

#[test]
fn voice_merge_missing_defaults_normalizes_invalid_values() {
    let mut settings = VoiceSettings {
        provider: "unknown".to_string(),
        enabled: true,
        dashscope_api_key: "sk-test".to_string(),
        region: "invalid".to_string(),
        model: String::new(),
        mimo_api_key: "mimo-test".to_string(),
        mimo_base_url: " https://api.xiaomimimo.com/v1/ ".to_string(),
        mimo_model: String::new(),
        custom_api_key: String::new(),
        custom_base_url: " http://127.0.0.1:9000/v1/ ".to_string(),
        custom_model: String::new(),
        custom_prefer_wav: false,
        local_model: "whisper".to_string(),
        language: Some(" ".to_string()),
        enable_itn: true,
        max_record_seconds: 999,
        show_floating_button: true,
        microphones: vec![
            VoiceMicrophone {
                device_id: "mic-a".to_string(),
                label: "A".to_string(),
            },
            VoiceMicrophone {
                device_id: " ".to_string(),
                label: String::new(),
            },
            VoiceMicrophone {
                device_id: "mic-a".to_string(),
                label: "dup".to_string(),
            },
        ],
        custom_words: vec![
            "  CC   Panes ".to_string(),
            "cc panes".to_string(),
            String::new(),
            "x".repeat(VOICE_CUSTOM_WORD_MAX_CHARS + 1),
            "Tauri".to_string(),
        ],
        remove_filler_words: true,
    };

    settings.merge_missing_defaults();
    assert_eq!(
        settings.custom_words,
        vec!["CC Panes".to_string(), "Tauri".to_string()]
    );
    assert_eq!(settings.microphones.len(), 1);
    assert_eq!(settings.microphones[0].label, "A");

    assert_eq!(settings.provider, "dashscope");
    assert_eq!(settings.local_model, "sense-voice");
    assert_eq!(settings.region, "cn");
    assert_eq!(settings.model, "qwen3-asr-flash");
    assert_eq!(settings.mimo_base_url, "https://api.xiaomimimo.com/v1");
    assert_eq!(settings.mimo_model, "mimo-v2.5");
    assert_eq!(settings.custom_base_url, "http://127.0.0.1:9000/v1");
    assert_eq!(settings.custom_model, "whisper-1");
    assert_eq!(settings.language, None);
    assert_eq!(settings.max_record_seconds, 60);
}

#[test]
fn voice_merge_keeps_custom_provider_and_backfills_legacy_config() {
    // 老配置没有 custom 字段：serde default 兜底 + merge 回填默认值
    let legacy: VoiceSettings =
        serde_json::from_str(r#"{"provider":"custom","dashscopeApiKey":"sk-keep"}"#).unwrap();
    let mut settings = legacy;
    settings.merge_missing_defaults();

    assert_eq!(settings.provider, "custom");
    assert_eq!(settings.dashscope_api_key, "sk-keep");
    assert_eq!(settings.custom_api_key, "");
    assert_eq!(settings.custom_base_url, "http://127.0.0.1:8080/v1");
    assert_eq!(settings.custom_model, "whisper-1");
    assert!(!settings.custom_prefer_wav);
}

#[test]
fn empty_legacy_app_settings_fall_back_to_section_defaults() {
    // 老 config.toml 完全没有这些节：整块回落默认，不能报错。
    let settings: AppSettings = toml::from_str("").expect("parse legacy settings");

    assert!(settings.cli_launchers.overrides.is_empty());

    assert!(!settings.wallpaper.enabled);
    assert_eq!(settings.wallpaper.kind, "none");
    assert!(settings.wallpaper.legacy_video.is_none());
    assert!(settings.wallpaper.legacy_music.is_none());

    assert!(settings.update.notify_enabled);
    assert_eq!(settings.update.skipped_version, None);
    assert_eq!(settings.update.last_notified_at, None);

    assert!(settings.tips.enabled);
    assert!(settings.tips.seen.is_empty());
    assert!(settings.tips.tried.is_empty());
    assert_eq!(settings.tips.dismiss_run, 0);
    assert_eq!(settings.tips.session_count, 0);

    assert!(settings.local_history.enabled);
    assert!(AppSettings::default().local_history.enabled);
}

#[test]
fn wallpaper_deserializes_partial_config() {
    let toml_str = r#"
            enabled = true
            kind = "image"
            file = "abc.png"
        "#;
    let settings: WallpaperSettings = toml::from_str(toml_str).expect("partial wallpaper");
    assert!(settings.enabled);
    assert_eq!(settings.file.as_deref(), Some("abc.png"));
    assert_eq!(settings.fit, "cover");
    assert!(settings.legacy_video.is_none());
    let out = toml::to_string(&settings).expect("serialize");
    assert!(!out.contains("video"), "{out}");
    assert!(!out.contains("music"), "{out}");
}

/// 动态壁纸移到 live-wallpaper 插件后，老 config.toml 里的视频 / 音乐配置
/// 照常能读，而且原样写回：启动时的插件交接按原始 TOML 读它们，不能被一次保存抹掉。
#[test]
fn legacy_video_and_music_wallpaper_config_loads_and_roundtrips() {
    let toml_str = r#"
[wallpaper]
enabled = true
kind = "video"
file = "abc.mp4"
opacity = 0.8

[wallpaper.video]
autoplay = true
playbackRate = 1.5
powerSaver = "never"

[wallpaper.music]
enabled = true
file = "song.mp3"
volume = 0.4
loopPlayback = false
"#;
    let mut settings: AppSettings = toml::from_str(toml_str).expect("legacy wallpaper");
    settings.merge_missing_defaults();
    assert!(settings.wallpaper.enabled);
    assert_eq!(settings.wallpaper.kind, "video");
    assert_eq!(settings.wallpaper.file.as_deref(), Some("abc.mp4"));
    assert_eq!(settings.wallpaper.opacity, 0.8);

    let out = toml::to_string_pretty(&settings).expect("serialize settings");
    let raw: toml::Value = toml::from_str(&out).expect("reparse");
    let wallpaper = &raw["wallpaper"];
    assert_eq!(wallpaper["kind"].as_str(), Some("video"));
    assert_eq!(wallpaper["video"]["playbackRate"].as_float(), Some(1.5));
    assert_eq!(wallpaper["video"]["powerSaver"].as_str(), Some("never"));
    assert_eq!(wallpaper["music"]["file"].as_str(), Some("song.mp3"));
    assert_eq!(wallpaper["music"]["volume"].as_float(), Some(0.4));
    assert_eq!(wallpaper["music"]["loopPlayback"].as_bool(), Some(false));

    // 走一遍前端 JSON 往返（get_settings → update_settings）后同样保留
    let json = serde_json::to_string(&settings).expect("to json");
    let back: AppSettings = serde_json::from_str(&json).expect("from json");
    assert_eq!(back.wallpaper.legacy_music, settings.wallpaper.legacy_music);
}

#[test]
fn legacy_wallpaper_blocks_survive_frontend_saves_without_them() {
    let current: WallpaperSettings =
        toml::from_str("kind = \"video\"\n[video]\nautoplay = false\n[music]\nenabled = true\n")
            .expect("legacy");
    let mut incoming = WallpaperSettings::default();
    incoming.keep_legacy_from(&current);
    assert_eq!(incoming.legacy_video, current.legacy_video);
    assert_eq!(incoming.legacy_music, current.legacy_music);
}

#[test]
fn legacy_wallpaper_nulls_are_stripped_so_toml_can_save() {
    let mut settings = WallpaperSettings {
        legacy_music: Some(serde_json::json!({ "enabled": true, "file": null })),
        ..WallpaperSettings::default()
    };
    settings.merge_missing_defaults();
    assert_eq!(
        settings.legacy_music,
        Some(serde_json::json!({ "enabled": true }))
    );
    toml::to_string(&settings).expect("serializes without nulls");
}

#[test]
fn glass_blur_clamps_out_of_range_to_zero() {
    let mut settings = WallpaperSettings {
        glass_blur: 999.0,
        ..WallpaperSettings::default()
    };
    settings.merge_missing_defaults();
    assert_eq!(settings.glass_blur, 0.0);

    let mut ok = WallpaperSettings {
        glass_blur: 12.0,
        ..WallpaperSettings::default()
    };
    ok.merge_missing_defaults();
    assert_eq!(ok.glass_blur, 12.0);
}

#[test]
fn wallpaper_override_config_keeps_unset_fields_absent_through_roundtrip() {
    // 关键：部分覆盖经 Rust 反序列化 + 再序列化后，未设字段必须仍然缺席，
    // 否则前端 resolveWallpaper 的「未设回落全局」在第一次保存后就失效。
    let json = r#"{"enabled":true,"kind":"image","file":"ws.png"}"#;
    let config: WallpaperOverrideConfig = serde_json::from_str(json).expect("partial override");

    assert_eq!(config.enabled, Some(true));
    assert!(config.dim.is_none());

    let out = serde_json::to_string(&config).expect("serialize override");
    assert!(!out.contains("dim"), "未设字段不应被补进序列化结果: {out}");
    assert!(!out.contains("terminalOpacity"), "{out}");
    assert!(out.contains("\"file\":\"ws.png\""));
}

/// 老 workspace.json 是被旧代码（config: WallpaperSettings）写出的**完整**对象，
/// 还可能带已移到插件的 video / music 覆盖：必须仍能读进来，多余的键忽略。
#[test]
fn legacy_full_override_config_still_deserializes() {
    let json = r#"{
            "enabled":true,"kind":"image","file":"ws.png","fit":"cover",
            "opacity":1.0,"blur":0.0,"dim":0.35,"terminalOpacity":0.85,
            "video":{"autoplay":true,"playbackRate":1.0,"pauseWhenUnfocused":true,"powerSaver":"auto"},
            "music":{"enabled":false,"file":null,"volume":0.5,"loopPlayback":true,"autoplay":true}
        }"#;
    let config: WallpaperOverrideConfig = serde_json::from_str(json).expect("legacy override");
    assert_eq!(config.enabled, Some(true));
    assert_eq!(config.file.as_deref(), Some("ws.png"));
    assert_eq!(config.dim, Some(0.35));
    let out = serde_json::to_string(&config).expect("serialize override");
    assert!(!out.contains("video") && !out.contains("music"), "{out}");
}

#[test]
fn wallpaper_merge_missing_defaults_clamps_invalid_values() {
    let mut settings = WallpaperSettings {
        kind: "gif".to_string(),
        fit: "stretch".to_string(),
        opacity: 3.0,
        blur: -1.0,
        dim: f64::NAN,
        terminal_opacity: -1.0,
        ..WallpaperSettings::default()
    };

    settings.merge_missing_defaults();

    assert_eq!(settings.kind, "none");
    assert_eq!(settings.fit, "cover");
    assert_eq!(settings.opacity, 1.0);
    assert_eq!(settings.blur, 0.0);
    assert_eq!(settings.dim, 0.35);
    assert_eq!(settings.terminal_opacity, 0.85);
}

/// terminalOpacity 下限从 0.3 放宽到 0：0 = 全透明，字直接浮在壁纸上。
#[test]
fn terminal_opacity_zero_is_valid_full_transparency() {
    let mut settings = WallpaperSettings {
        terminal_opacity: 0.0,
        ..WallpaperSettings::default()
    };
    settings.merge_missing_defaults();
    assert_eq!(settings.terminal_opacity, 0.0);

    let mut low = WallpaperSettings {
        terminal_opacity: 0.1,
        ..WallpaperSettings::default()
    };
    low.merge_missing_defaults();
    assert_eq!(low.terminal_opacity, 0.1);
}

#[test]
fn legacy_general_settings_fall_back_for_newer_keys() {
    let toml_str = r#"
            closeToTray = true
            autoStart = false
            language = "zh-CN"
        "#;
    let settings: GeneralSettings = toml::from_str(toml_str).expect("parse legacy general");
    assert!(!settings.disable_wsl_usage_scan);
    assert!(!GeneralSettings::default().disable_wsl_usage_scan);
    assert!(settings.show_system_resources);
    assert!(GeneralSettings::default().show_system_resources);
}

#[test]
fn local_history_explicit_disable_is_preserved() {
    let settings: AppSettings = toml::from_str(
        r#"
                [localHistory]
                enabled = false
            "#,
    )
    .expect("parse local history settings");
    assert!(!settings.local_history.enabled);
}

#[test]
fn cli_launcher_settings_returns_trimmed_command() {
    let settings = CliLauncherSettings {
        overrides: HashMap::from([(
            "claude".to_string(),
            CliLauncherOverride {
                command: "  C:\\Tools\\claude-wrapper.exe  ".to_string(),
            },
        )]),
    };

    assert_eq!(
        settings.command_for("claude"),
        Some("C:\\Tools\\claude-wrapper.exe")
    );
    assert_eq!(settings.command_for("codex"), None);
}

#[test]
fn cli_launcher_merge_missing_defaults_removes_blank_commands() {
    let mut settings = CliLauncherSettings {
        overrides: HashMap::from([
            (
                " claude ".to_string(),
                CliLauncherOverride {
                    command: "  claude-wrapper  ".to_string(),
                },
            ),
            (
                "codex".to_string(),
                CliLauncherOverride {
                    command: "  ".to_string(),
                },
            ),
            (
                " ".to_string(),
                CliLauncherOverride {
                    command: "tool".to_string(),
                },
            ),
        ]),
    };

    settings.merge_missing_defaults();

    assert_eq!(settings.overrides.len(), 1);
    assert_eq!(settings.command_for("claude"), Some("claude-wrapper"));
    assert_eq!(settings.command_for("codex"), None);
}

#[test]
fn settings_v2_migrates_pane_focus_defaults_once() {
    let mut settings = AppSettings {
        settings_version: 1,
        ..AppSettings::default()
    };
    settings
        .shortcuts
        .bindings
        .insert("focus-pane-left".to_string(), "Alt+Left".to_string());
    settings.merge_missing_defaults();
    assert_eq!(settings.settings_version, 2);
    assert_eq!(
        settings.shortcuts.bindings.get("focus-pane-left"),
        Some(&"Ctrl+Alt+Left".to_string())
    );

    // 已是 v2：用户再手动改回 Alt+Left 要保留
    settings
        .shortcuts
        .bindings
        .insert("focus-pane-left".to_string(), "Alt+Left".to_string());
    settings.merge_missing_defaults();
    assert_eq!(
        settings.shortcuts.bindings.get("focus-pane-left"),
        Some(&"Alt+Left".to_string())
    );
}
