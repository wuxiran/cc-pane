//! Antigravity（`agy`）：会话格式没有核实过，只声明登录状态。
use super::*;

pub(super) struct AntigravitySessions;

impl CliSessionStore for AntigravitySessions {
    fn id(&self) -> &'static str {
        "antigravity"
    }
    /// 登录后由 CLI 自己报告账号；它把凭据放在哪个文件里没有核实过，不猜。
    fn login_status(&self, _probe: &LoginProbe) -> LoginAccountStatus {
        LoginAccountStatus::unknown("antigravity_reports_in_cli")
    }
}
