//! 桌宠 / 任务球设置。

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CCChanSettings {
    /// 没有 Bot（或 Bot 没选形象）时用的角色。
    #[serde(default = "default_ccchan_pet_id")]
    pub default_pet_id: String,
    // 宠物模块默认不打开：开机自动显示与浮窗可见均默认 false（bool 的 serde
    // 默认即 false）。老用户已持久化的设置不受影响，仅全新安装默认隐藏。
    #[serde(default)]
    pub auto_start: bool,
    #[serde(default)]
    pub window_visible: bool,
    #[serde(default)]
    pub window_x: Option<f64>,
    #[serde(default)]
    pub window_y: Option<f64>,
    /// window_x/y 是否为物理像素。旧版本存的是逻辑像素（缺字段 = false），
    /// 首次恢复时按主显示器 scale 换算，之后统一以物理像素落盘。
    #[serde(default)]
    pub window_pos_physical: bool,
    #[serde(default = "default_ccchan_pet_size")]
    pub pet_size: f64,
    /// 桌宠当前代表的 Bot；None / 已删除 = 回退到第一个 Bot，没有 Bot 时用 cc酱。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub active_bot_id: Option<String>,
    /// 外观：桌宠 / 任务球（缺字段 = 桌宠，旧配置兼容）。
    #[serde(default)]
    pub appearance: CCChanAppearance,
    /// 任务球列表排序：最近输入优先 / 需要我优先。
    #[serde(default)]
    pub orb_sort: CCChanOrbSort,
    /// 任务球列表「悬停即切换」。默认关：停留就切走容易误切，点一下才切。
    #[serde(default)]
    pub orb_hover_switch: bool,
}

/// ccchan 窗口外观。窗口尺寸随外观变化（见 src-tauri ccchan_window.rs）。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum CCChanAppearance {
    #[default]
    Pet,
    Orb,
}

/// 任务球列表排序。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum CCChanOrbSort {
    /// 最近一次键盘输入越近越前。
    #[default]
    Recent,
    /// 状态权重优先（等你回复 › 出错 › …）。
    Attention,
}

pub const CCCHAN_PET_SIZE_MIN: f64 = 80.0;
pub const CCCHAN_PET_SIZE_MAX: f64 = 240.0;

impl CCChanSettings {
    pub fn merge_missing_defaults(&mut self) {
        if self.default_pet_id.trim().is_empty() {
            self.default_pet_id = default_ccchan_pet_id();
        }
        if !self.pet_size.is_finite()
            || !(CCCHAN_PET_SIZE_MIN..=CCCHAN_PET_SIZE_MAX).contains(&self.pet_size)
        {
            self.pet_size = default_ccchan_pet_size();
        }
        self.active_bot_id = self
            .active_bot_id
            .take()
            .map(|id| id.trim().to_string())
            .filter(|id| !id.is_empty());
    }
}

fn default_ccchan_pet_id() -> String {
    // 与前端 useCCChanStore 的 DEFAULT_CCCHAN_SETTINGS / FALLBACK_PET 保持一致。
    "homie".to_string()
}

fn default_ccchan_pet_size() -> f64 {
    120.0
}

impl Default for CCChanSettings {
    fn default() -> Self {
        Self {
            default_pet_id: default_ccchan_pet_id(),
            auto_start: false,
            window_visible: false,
            window_x: None,
            window_y: None,
            window_pos_physical: false,
            pet_size: default_ccchan_pet_size(),
            active_bot_id: None,
            appearance: CCChanAppearance::Pet,
            orb_sort: CCChanOrbSort::Recent,
            orb_hover_switch: false,
        }
    }
}
