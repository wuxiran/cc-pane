//! 语音输入设置。

use super::default_true;
use serde::{Deserialize, Serialize};

/// 语音输入设置
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VoiceSettings {
    #[serde(default = "default_voice_provider")]
    pub provider: String,
    #[serde(default)]
    pub enabled: bool,
    #[serde(default)]
    pub dashscope_api_key: String,
    /// Qwen-ASR OpenAI 兼容 API 地域: "cn" | "intl"
    #[serde(default = "default_voice_region")]
    pub region: String,
    #[serde(default = "default_voice_model")]
    pub model: String,
    #[serde(default)]
    pub mimo_api_key: String,
    #[serde(default = "default_voice_mimo_base_url")]
    pub mimo_base_url: String,
    #[serde(default = "default_voice_mimo_model")]
    pub mimo_model: String,
    /// 自定义 OpenAI 兼容 provider（/v1/audio/transcriptions multipart）。
    /// apiKey 允许为空——本地 whisper.cpp server / faster-whisper 无鉴权。
    #[serde(default)]
    pub custom_api_key: String,
    #[serde(default = "default_voice_custom_base_url")]
    pub custom_base_url: String,
    #[serde(default = "default_voice_custom_model")]
    pub custom_model: String,
    /// 录音先在前端转成 WAV 再发送（目标服务不支持 WebM 时开启）
    #[serde(default)]
    pub custom_prefer_wav: bool,
    /// 本地转写（provider = "local"）用的模型 id，见 src-tauri voice_local/catalog.rs
    #[serde(default = "default_voice_local_model")]
    pub local_model: String,
    /// 可选语种；为空时交给模型自动识别
    #[serde(default)]
    pub language: Option<String>,
    #[serde(default)]
    pub enable_itn: bool,
    #[serde(default = "default_voice_max_record_seconds")]
    pub max_record_seconds: u32,
    /// 是否在终端右下角显示语音悬浮按钮（关闭后仍可用快捷键触发录音）
    #[serde(default = "default_true")]
    pub show_floating_button: bool,
    /// 麦克风优先级：录音用列表里第一个已连接的设备；deviceId "default" 代表系统默认。
    /// 空列表 = 系统默认。
    #[serde(default)]
    pub microphones: Vec<VoiceMicrophone>,
    /// 词典：人名、术语等，转写时作为上下文提示给服务（最多 100 条）。
    #[serde(default)]
    pub custom_words: Vec<String>,
    /// 去掉转写结果里的「嗯」「呃」「um」「uh」等语气词
    #[serde(default = "default_true")]
    pub remove_filler_words: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct VoiceMicrophone {
    pub device_id: String,
    #[serde(default)]
    pub label: String,
}

pub const VOICE_CUSTOM_WORDS_LIMIT: usize = 100;
/// 与 src-tauri voice_local/catalog.rs 的 LOCAL_MODELS 保持一致
pub const VOICE_LOCAL_MODELS: [&str; 2] = ["sense-voice", "qwen3-asr"];
pub const VOICE_CUSTOM_WORD_MAX_CHARS: usize = 50;

impl VoiceSettings {
    pub fn merge_missing_defaults(&mut self) {
        if !matches!(
            self.provider.as_str(),
            "dashscope" | "mimo" | "custom" | "local"
        ) {
            self.provider = default_voice_provider();
        }
        if !matches!(self.region.as_str(), "cn" | "intl") {
            self.region = default_voice_region();
        }
        if self.model.trim().is_empty() {
            self.model = default_voice_model();
        }
        if self.mimo_base_url.trim().is_empty() {
            self.mimo_base_url = default_voice_mimo_base_url();
        } else {
            self.mimo_base_url = self.mimo_base_url.trim().trim_end_matches('/').to_string();
        }
        if self.mimo_model.trim().is_empty() {
            self.mimo_model = default_voice_mimo_model();
        }
        if self.custom_base_url.trim().is_empty() {
            self.custom_base_url = default_voice_custom_base_url();
        } else {
            self.custom_base_url = self
                .custom_base_url
                .trim()
                .trim_end_matches('/')
                .to_string();
        }
        if self.custom_model.trim().is_empty() {
            self.custom_model = default_voice_custom_model();
        }
        if !VOICE_LOCAL_MODELS.contains(&self.local_model.as_str()) {
            self.local_model = default_voice_local_model();
        }
        if let Some(language) = self.language.as_ref() {
            if language.trim().is_empty() {
                self.language = None;
            }
        }
        if !(1..=300).contains(&self.max_record_seconds) {
            self.max_record_seconds = default_voice_max_record_seconds();
        }
        let mut seen_words = std::collections::HashSet::new();
        self.custom_words = std::mem::take(&mut self.custom_words)
            .into_iter()
            .map(|word| word.split_whitespace().collect::<Vec<_>>().join(" "))
            .filter(|word| {
                !word.is_empty()
                    && word.chars().count() <= VOICE_CUSTOM_WORD_MAX_CHARS
                    && seen_words.insert(word.to_lowercase())
            })
            .take(VOICE_CUSTOM_WORDS_LIMIT)
            .collect();
        let mut seen_mics = std::collections::HashSet::new();
        self.microphones.retain(|mic| {
            !mic.device_id.trim().is_empty() && seen_mics.insert(mic.device_id.clone())
        });
    }
}

fn default_voice_provider() -> String {
    "dashscope".to_string()
}

fn default_voice_region() -> String {
    "cn".to_string()
}

fn default_voice_model() -> String {
    "qwen3-asr-flash".to_string()
}

fn default_voice_mimo_base_url() -> String {
    "https://api.xiaomimimo.com/v1".to_string()
}

fn default_voice_mimo_model() -> String {
    "mimo-v2.5".to_string()
}

fn default_voice_custom_base_url() -> String {
    "http://127.0.0.1:8080/v1".to_string()
}

fn default_voice_custom_model() -> String {
    "whisper-1".to_string()
}

fn default_voice_local_model() -> String {
    VOICE_LOCAL_MODELS[0].to_string()
}

fn default_voice_max_record_seconds() -> u32 {
    60
}

impl Default for VoiceSettings {
    fn default() -> Self {
        Self {
            provider: default_voice_provider(),
            enabled: false,
            dashscope_api_key: String::new(),
            region: default_voice_region(),
            model: default_voice_model(),
            mimo_api_key: String::new(),
            mimo_base_url: default_voice_mimo_base_url(),
            mimo_model: default_voice_mimo_model(),
            custom_api_key: String::new(),
            custom_base_url: default_voice_custom_base_url(),
            custom_model: default_voice_custom_model(),
            custom_prefer_wav: false,
            local_model: default_voice_local_model(),
            language: None,
            enable_itn: false,
            max_record_seconds: default_voice_max_record_seconds(),
            show_floating_button: true,
            microphones: Vec::new(),
            custom_words: Vec::new(),
            remove_filler_words: true,
        }
    }
}
