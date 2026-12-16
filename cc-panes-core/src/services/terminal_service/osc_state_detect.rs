//! OSC 会话状态信号检测器（in-band 通道）。
//!
//! 挂在 PTY 读线程的字节流上，识别两类 OSC 序列并转为状态机事件：
//! - `OSC 777;notify;CCPanes;<agent>;<event>` — cc-panes-cli-hook 经
//!   `terminalSequence` 写入终端的自定义标记，`<event>` 为 cc-pane 事件名
//!   （prompt-before / tool-before / turn-end / waiting-input / ...）
//! - `OSC 133;C;<cmd>` / `OSC 133;D;<exit>` — shell 集成命令边界：
//!   命令行匹配已知 agent 时武装检测器，`D` 携带退出码
//!
//! 不识别非 CCPanes 的 777：任意第三方通知都会被映射成状态跃迁，
//! agent 工作期间的一条桌面通知就能把状态误标成"等待输入"（审阅发现），
//! 收益不抵误报。
//!
//! `OSC 7501;state=<s>[:kind=<k>][:app=<a>][:msg=<base64>]` — Antigravity CLI（agy ≥1.4.0，
//! `AGY_CLI_OSC7501=on`）的终端状态协议。2026-12-13 用 agy 1.5.22 在 PTY 里实录到的值：
//! `working`（可带 msg）、`blocked` + `kind=permission`（信任目录 / 工具审批）或
//! `kind=auth`（启动瞬间、登录态加载前的一闪）、`done`（msg 是最终回复）、`idle`。
//! 映射：working → prompt-before；blocked（auth 以外）→ waiting-input；done → turn-end；
//! failed / error（CHANGELOG 有「failed」，值名未实录）→ error。同一状态连发（working 换 msg）
//! 只报第一次。边界（审阅后修订）：
//! - idle 只在上一个状态是 working / blocked 时上报 [`OscSignal::AgyIdle`]：这一轮真进过
//!   working（中途取消）才算一轮结束；没进过（启动时的信任目录确认）只回到「启动中」。
//!   两者都不洗掉已有的 Error（HTTP 的 Stop hook 报了 error 之后 agy 再报 idle）。done 之后紧跟的
//!   idle 不重复上报。
//! - `kind=auth` 启动瞬间必闪一次，先挂起；工作过之后再出现、或持续超过 [`AGY_AUTH_PERSIST`]
//!   （有新输出时判定）才报 waiting-input。
//! - 长 `done`：msg 是 base64 的最终回复。缓冲只存前 [`OSC_MAX`]（2 KiB，状态字段都在前面），
//!   之后最多再跳过 [`OSC7501_SKIP_MAX`]（256 KiB）找结束符（BEL 或 ST），照常上报；更长的整条丢弃，
//!   解析回到 Ground，后续序列不受影响。
//!
//! Codex 也报同一协议（0.177.4 在 PTY 里实录：`working` / `done` / `blocked:kind=permission` /
//! `idle`，都带 `app=codex`；按 Esc 打断是 working → idle，没有 done），映射相同。
//!
//! 来源限定（[`Osc7501Scope`]，由 adapter 的 `terminal_state()` 声明）：CLI 自己的 PTY 只收它
//! 自己的；shell 标签页收所有声明过的 app 但必须带标签；没声明的 CLI 一概不收。`133;D`（命令结束）清掉这次
//! 运行的 7501 状态，同一个 shell 里再跑 agy 不继承上一次的去重记忆。
//!
//! `OSC 9;4`（ConEmu 进度协议）例外：识别其 running/paused/error/indeterminate
//! 子状态，但只产出 `OscSignal::Progress`——**独立徽章通道，绝不进入会话
//! 状态机**（docs/105 F5.2：hook 权威状态优先，徽章不与之打架）。
//! 普通桌面通知 `9;<文本>` 仍被忽略。
//!
//! 设计原则（移植自 Terax agent_detect.rs, MIT）：状态信号**只来自 OSC 序列，
//! 绝不来自原始输出文本**——TUI 持续重绘不会引起任何状态抖动。Ground 态按
//! ESC 跳跃扫描（不逐字节进状态机），TUI 刷屏热路径开销接近单次 memchr。
//!
//! 与 HTTP hook 通道的关系：同一个 hook 事件可能经 HTTP POST 和本通道双份到达
//! （hook 先阻塞 POST 再输出 OSC，HTTP 恒先应用），去重在
//! `SessionStateMachine::on_event_with_channel` 做，本模块只负责解析。

use std::time::{Duration, Instant};

use cc_cli_adapters::CliToolRegistry;

const ESC: u8 = 0x1b;
const BEL: u8 = 0x07;
const OSC_INTRO: u8 = b']';
const ST_FINAL: u8 = b'\\';

/// OSC 序列体最大长度，超过即丢弃（防御异常输入撑爆缓冲）
const OSC_MAX: usize = 2048;

/// OSC 7501 的 `msg` 是 base64 的最终回复，长回复会超过 [`OSC_MAX`]；状态字段在前，所以超长的
/// 7501 只截断缓冲、继续找结束符，最多再跳过这么多字节（防止永不结束的序列吞掉输出）。
const OSC7501_SKIP_MAX: usize = 256 * 1024;
const OSC7501_PREFIX: &[u8] = b"7501;";
/// `blocked:kind=auth` 在启动瞬间（登录态加载前）必闪一次；没工作过且持续超过这么久才算真的
/// 在等登录。只在有新输出时判定（读线程没有定时器），登录页会持续输出提示 / 回显。
const AGY_AUTH_PERSIST: Duration = Duration::from_secs(5);

/// 已知 agent CLI 命令名（`133;C` 命令行匹配 + `777` 标记白名单）
const DEFAULT_AGENTS: &[&str] = &["claude", "codex", "gemini", "opencode"];

/// cc-panes-cli-hook 发出的 OSC 777 标记前缀，
/// 完整格式 `777;notify;CCPanes;<agent>;<event>`。
const CCPANES_MARKER: &[u8] = b"notify;CCPanes;";

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum State {
    Ground,
    Esc,
    Osc,
    OscEsc,
}

/// 检测器输出的信号，由 PTY 读线程映射为 `CcPaneEvent` 汇入状态机。
#[derive(Clone, PartialEq, Eq, Debug)]
pub(super) enum OscSignal {
    /// `133;C;<cmd>` 命令行匹配到已知 agent（shell 集成，能确认 agent 启动时刻）。
    /// 777 自武装**不发**此信号：launch_task 会话的 session-init 已走 HTTP，
    /// 首个 777 标记（首次 prompt）若再发 Started 会把状态打回 Initializing 闪烁。
    Started { agent: String },
    /// `777;notify;CCPanes;...` 携带的 cc-pane 事件名
    Event { name: String },
    /// `133;D;<exit>`：武装期间的命令结束，退出码可能缺失
    CommandExited { exit_code: Option<i32> },
    /// agy 7501 `state=idle`，且上一个状态是 working / blocked。`turn_ended` = 这一轮真的进过
    /// working（中途取消）；false = 只是启动时的确认框（信任目录 / 登录）结束，不算一轮。
    /// 两者都**不清除 Error**（HTTP hook 报了 error 之后 agy 再报 idle）。
    AgyIdle { turn_ended: bool },
    /// `9;4;<state>[;<progress>]`：ConEmu 进度协议，**仅用于前端活动徽章动画**
    /// （F5 兜底通道），不参与状态机跃迁。progress 为 0-100（state=0 无意义）。
    Progress { state: ProgressState, progress: u8 },
}

/// `OSC 9;4` 子状态（ConEmu 协议值，Pebrel 1.4.1 同款语义）。
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum ProgressState {
    /// 0：无进度（清除徽章）
    None,
    /// 1：进行中（progress 为百分比，可省略）
    Running,
    /// 2：暂停/等待（如需要输入）
    Paused,
    /// 3：错误
    Error,
    /// 4：不确定进度（忙但无百分比）
    Indeterminate,
}

/// agy OSC 7501 的会话状态（只记会影响映射的几种）。
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum AgyTerminalState {
    Working,
    Blocked,
    Done,
    Idle,
    Failed,
}

/// 这个 PTY 接受哪些 OSC 7501 序列，由各 adapter 的 `terminal_state()` 决定。
/// 任何程序都能吐出这个格式，所以只认声明过的来源。
#[derive(Clone, PartialEq, Eq, Debug, Default)]
pub(super) struct Osc7501Scope {
    /// 接受的 `app=` 值
    apps: Vec<&'static str>,
    /// 不带 `app` 的是否也收（只在 CLI 自己的 PTY 里可能为真）
    accepts_untagged: bool,
}

impl Osc7501Scope {
    /// CLI 自己的 PTY 只收它自己的；普通 shell 标签页收所有已声明的 app（用户在里面手动跑），
    /// 但必须带标签；没声明过的 CLI 一概不收。
    pub(super) fn for_cli_tool(registry: &CliToolRegistry, cli_tool_id: &str) -> Self {
        if matches!(cli_tool_id, "none" | "") {
            return Self {
                apps: registry
                    .adapters()
                    .filter_map(|adapter| adapter.terminal_state())
                    .map(|state| state.app)
                    .collect(),
                accepts_untagged: false,
            };
        }
        registry
            .get(cli_tool_id)
            .and_then(|adapter| adapter.terminal_state())
            .map(|state| Self {
                apps: vec![state.app],
                accepts_untagged: state.accepts_untagged,
            })
            .unwrap_or_default()
    }

    fn accepts(&self, app: Option<&str>) -> bool {
        match app {
            Some(app) => self.apps.contains(&app),
            None => self.accepts_untagged,
        }
    }
}

/// 字节级 OSC 解析状态机。每个 PTY 会话一个实例，读线程独占，无锁。
pub(super) struct OscStateDetector {
    /// OSC 7501 的接受范围（见 [`Osc7501Scope`]）
    osc7501_scope: Osc7501Scope,
    agents: Vec<String>,
    state: State,
    osc: Vec<u8>,
    /// 武装 = 已确认 agent 在此会话中运行（133;C 匹配或 777 自报）
    armed: bool,
    /// 上一个 OSC 7501 状态（去重连发 + 判断 idle 是否要补 turn-end）
    agy_state: Option<AgyTerminalState>,
    /// 这一轮（上一次 done / idle 之后）进过 working
    agy_turn_working: bool,
    /// 这次运行里进过 working（之后的 auth 不再是启动闪烁）
    agy_seen_working: bool,
    /// 挂起的 `blocked:kind=auth` 的开始时间（启动闪烁还是真的在等登录，见 [`AGY_AUTH_PERSIST`]）
    agy_auth_since: Option<Instant>,
    /// 当前处理的这段输出的时间（[`Self::process_at`]）
    now: Instant,
    /// 当前 OSC 7501 体超过 [`OSC_MAX`] 后跳过的字节数（0 = 未截断）
    osc_truncated: usize,
}

impl OscStateDetector {
    pub(super) fn new() -> Self {
        Self {
            agents: DEFAULT_AGENTS.iter().map(|s| s.to_string()).collect(),
            osc7501_scope: Osc7501Scope::default(),
            state: State::Ground,
            osc: Vec::new(),
            armed: false,
            agy_state: None,
            agy_turn_working: false,
            agy_seen_working: false,
            agy_auth_since: None,
            now: Instant::now(),
            osc_truncated: 0,
        }
    }

    pub(super) fn with_osc7501_scope(mut self, scope: Osc7501Scope) -> Self {
        self.osc7501_scope = scope;
        self
    }

    /// 喂入一段原始 PTY 输出。信号只由完整 OSC 序列触发，
    /// 序列可跨 chunk 分片。
    ///
    /// 热路径：TUI 刷屏时几乎每个 chunk 都含 ESC（CSI/SGR 洪流），逐字节
    /// 状态机会让读线程遍历量翻倍。Ground 态用 position() 直接跳到下一个
    /// ESC，普通输出段零逐字节分发。
    pub(super) fn process<F: FnMut(OscSignal)>(&mut self, input: &[u8], emit: F) {
        self.process_at(input, Instant::now(), emit);
    }

    /// [`Self::process`]，时间由调用方给（测试用；读线程传 `Instant::now()`）。
    pub(super) fn process_at<F: FnMut(OscSignal)>(
        &mut self,
        input: &[u8],
        now: Instant,
        mut emit: F,
    ) {
        self.now = now;
        self.check_pending_auth(&mut emit);
        let mut i = 0;
        while i < input.len() {
            if self.state == State::Ground {
                match input[i..].iter().position(|&b| b == ESC) {
                    Some(offset) => {
                        i += offset + 1;
                        self.state = State::Esc;
                        continue;
                    }
                    None => return,
                }
            }
            let b = input[i];
            i += 1;
            match self.state {
                State::Ground => unreachable!("Ground handled by skip loop above"),
                State::Esc => match b {
                    OSC_INTRO => {
                        self.state = State::Osc;
                        self.osc.clear();
                        self.osc_truncated = 0;
                    }
                    ESC => {}
                    _ => self.state = State::Ground,
                },
                State::Osc => match b {
                    BEL => {
                        self.finish_osc(&mut emit);
                        self.state = State::Ground;
                    }
                    ESC => self.state = State::OscEsc,
                    _ => {
                        if self.osc.len() < OSC_MAX {
                            self.osc.push(b);
                        } else if self.osc.starts_with(OSC7501_PREFIX)
                            && self.osc_truncated < OSC7501_SKIP_MAX
                        {
                            self.osc_truncated += 1;
                        } else {
                            self.osc.clear();
                            self.osc_truncated = 0;
                            self.state = State::Ground;
                        }
                    }
                },
                State::OscEsc => match b {
                    ST_FINAL => {
                        self.finish_osc(&mut emit);
                        self.state = State::Ground;
                    }
                    ESC => {}
                    _ => {
                        self.osc.clear();
                        self.state = State::Ground;
                    }
                },
            }
        }
    }

    fn finish_osc<F: FnMut(OscSignal)>(&mut self, emit: &mut F) {
        let body = std::mem::take(&mut self.osc);
        let truncated = std::mem::take(&mut self.osc_truncated) > 0;
        if truncated && !body.starts_with(OSC7501_PREFIX) {
            return;
        }
        let (ps, pt) = match body.iter().position(|&c| c == b';') {
            Some(i) => (&body[..i], &body[i + 1..]),
            None => (&body[..], &body[0..0]),
        };
        match ps {
            b"133" => self.handle_osc133(pt, emit),
            b"777" => self.handle_osc777(pt, emit),
            b"9" => self.handle_osc9(pt, emit),
            b"7501" => self.handle_osc7501(pt, emit),
            _ => {}
        }
    }

    /// `7501;state=<s>[:kind=<k>][:app=<a>][:msg=<base64>]` → cc-pane 事件（见模块头）。
    /// 查询形态 `7501;?` 与认不出的状态静默忽略。
    fn handle_osc7501<F: FnMut(OscSignal)>(&mut self, pt: &[u8], emit: &mut F) {
        let Ok(text) = std::str::from_utf8(pt) else {
            return;
        };
        let mut state = None;
        let mut kind = None;
        let mut app = None;
        for field in text.split(':') {
            match field.split_once('=') {
                Some(("state", value)) => state = Some(value),
                Some(("kind", value)) => kind = Some(value),
                Some(("app", value)) => app = Some(value),
                _ => {}
            }
        }
        if !self.osc7501_scope.accepts(app) {
            return;
        }
        let next = match state {
            Some("working") => AgyTerminalState::Working,
            Some("blocked") if kind == Some("auth") && !self.agy_seen_working => {
                // 启动瞬间（登录态加载前）必闪一次 kind=auth，先挂起；持续才算等待输入
                self.agy_auth_since.get_or_insert(self.now);
                self.armed = true;
                self.check_pending_auth(emit);
                return;
            }
            Some("blocked") => AgyTerminalState::Blocked,
            Some("done") => AgyTerminalState::Done,
            Some("idle") => AgyTerminalState::Idle,
            Some("failed" | "error") => AgyTerminalState::Failed,
            _ => return,
        };
        self.agy_auth_since = None;
        // agy 自报状态即证明 agent 在跑：同 777 静默自武装，让 shell 标签页的 133;D 能报退出
        self.armed = true;
        let previous = self.agy_state.replace(next);
        let turn_working = self.agy_turn_working;
        match next {
            AgyTerminalState::Working => {
                self.agy_turn_working = true;
                self.agy_seen_working = true;
            }
            AgyTerminalState::Done | AgyTerminalState::Idle => self.agy_turn_working = false,
            AgyTerminalState::Blocked | AgyTerminalState::Failed => {}
        }
        if previous == Some(next) {
            return;
        }
        let signal = match next {
            AgyTerminalState::Working => event_signal("prompt-before"),
            AgyTerminalState::Blocked => event_signal("waiting-input"),
            AgyTerminalState::Done => event_signal("turn-end"),
            AgyTerminalState::Failed => event_signal("error"),
            AgyTerminalState::Idle => match previous {
                Some(AgyTerminalState::Working | AgyTerminalState::Blocked) => OscSignal::AgyIdle {
                    turn_ended: turn_working,
                },
                _ => return,
            },
        };
        emit(signal);
    }

    /// 挂起的 auth 持续超过 [`AGY_AUTH_PERSIST`] → 报一次等待输入。
    fn check_pending_auth<F: FnMut(OscSignal)>(&mut self, emit: &mut F) {
        let Some(since) = self.agy_auth_since else {
            return;
        };
        if self.now.saturating_duration_since(since) < AGY_AUTH_PERSIST {
            return;
        }
        self.agy_auth_since = None;
        if self.agy_state.replace(AgyTerminalState::Blocked) != Some(AgyTerminalState::Blocked) {
            emit(event_signal("waiting-input"));
        }
    }

    /// 清掉一次 agy 运行的 7501 状态（去重记忆等）。
    fn reset_agy_run(&mut self) {
        self.agy_state = None;
        self.agy_turn_working = false;
        self.agy_seen_working = false;
        self.agy_auth_since = None;
    }

    /// `9;4;<state>[;<progress>]` → Progress 信号。
    /// 只认 state ≤ 4；`9;<通知文本>` 等非进度格式静默忽略（保持原有防误报约束）。
    /// 不武装、不发 Started、不进状态机——纯徽章兜底通道。
    fn handle_osc9<F: FnMut(OscSignal)>(&mut self, pt: &[u8], emit: &mut F) {
        let Some(tail) = pt.strip_prefix(b"4;") else {
            return;
        };
        let Ok(text) = std::str::from_utf8(tail) else {
            return;
        };
        let (state_s, progress_s) = match text.split_once(';') {
            Some((a, b)) => (a, Some(b)),
            None => (text, None),
        };
        let Ok(state_num) = state_s.trim().parse::<u8>() else {
            return;
        };
        let state = match state_num {
            0 => ProgressState::None,
            1 => ProgressState::Running,
            2 => ProgressState::Paused,
            3 => ProgressState::Error,
            4 => ProgressState::Indeterminate,
            _ => return,
        };
        let progress = progress_s
            .and_then(|s| s.trim().parse::<u16>().ok())
            .unwrap_or(0)
            .min(100) as u8;
        emit(OscSignal::Progress { state, progress });
    }

    fn handle_osc777<F: FnMut(OscSignal)>(&mut self, pt: &[u8], emit: &mut F) {
        let Some(tail) = pt.strip_prefix(CCPANES_MARKER) else {
            return;
        };
        // PTY 输出不可信：agent 名必须在白名单里才生效
        let Some(i) = tail.iter().position(|&c| c == b';') else {
            return;
        };
        let Ok(agent) = std::str::from_utf8(&tail[..i]) else {
            return;
        };
        if !self.agents.iter().any(|a| a == agent) {
            return;
        }
        let Ok(event) = std::str::from_utf8(&tail[i + 1..]) else {
            return;
        };
        if event.is_empty() || event.len() > 64 {
            return;
        }
        // hook 标记到达即证明 agent 在跑：静默自武装（不发 Started——
        // 事件本身携带状态，多发 SessionInit 会造成 Initializing 闪烁），
        // 武装的意义是让后续 133;D 能上报 agent 退出。
        self.armed = true;
        emit(OscSignal::Event {
            name: event.to_string(),
        });
    }

    fn handle_osc133<F: FnMut(OscSignal)>(&mut self, pt: &[u8], emit: &mut F) {
        match pt.first() {
            Some(b'C') => {
                if self.armed {
                    return;
                }
                let cmd = pt.strip_prefix(b"C;").unwrap_or(b"");
                if let Some(agent) = self.match_agent(cmd) {
                    self.armed = true;
                    emit(OscSignal::Started { agent });
                }
            }
            Some(b'D') if self.armed => {
                self.armed = false;
                // 命令结束：同一个 shell 里下一次 agy 从干净状态开始（否则首个 working 会被
                // 当成「同一状态连发」吞掉）
                self.reset_agy_run();
                let exit_code = pt
                    .strip_prefix(b"D;")
                    .and_then(|s| std::str::from_utf8(s).ok())
                    .and_then(|s| s.trim().parse::<i32>().ok());
                emit(OscSignal::CommandExited { exit_code });
            }
            _ => {}
        }
    }

    /// 命令行 token 匹配已知 agent：容忍路径前缀（`/usr/local/bin/codex`）、
    /// 包装器（`npx claude`）和 dash 别名（`claude-xxx`），
    /// 但不误配 `cat claude.txt` 或 `claudexyz`。
    fn match_agent(&self, cmd: &[u8]) -> Option<String> {
        let cmd = std::str::from_utf8(cmd).ok()?;
        for token in cmd.split_whitespace() {
            if token.starts_with('-') {
                continue;
            }
            let base = token.rsplit(['/', '\\']).next().unwrap_or(token);
            // Windows 下可能带 .exe/.cmd 扩展名
            let base = base
                .strip_suffix(".exe")
                .or_else(|| base.strip_suffix(".cmd"))
                .unwrap_or(base);
            if let Some(agent) = self.agents.iter().find(|a| {
                base.strip_prefix(a.as_str())
                    .is_some_and(|rest| rest.is_empty() || rest.starts_with('-'))
            }) {
                return Some(agent.clone());
            }
        }
        None
    }
}

fn event_signal(name: &str) -> OscSignal {
    OscSignal::Event {
        name: name.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Instant;

    fn detector_for(cli_tool: &str) -> OscStateDetector {
        let registry = CliToolRegistry::with_builtin_adapters();
        OscStateDetector::new().with_osc7501_scope(Osc7501Scope::for_cli_tool(&registry, cli_tool))
    }

    /// shell 标签页
    fn detector() -> OscStateDetector {
        detector_for("none")
    }

    /// Codex 0.177.4 实录序列：一轮完成、审批、按 Esc 打断。
    #[test]
    fn codex_terminal_state_maps_to_turn_events() {
        let mut d = detector_for("codex");
        let mut feed = |state: &str| run(&mut d, &osc(&format!("7501;state={state}")));
        assert!(feed("idle:app=codex").is_empty());
        assert_eq!(feed("working:app=codex"), vec![event("prompt-before")]);
        assert_eq!(
            feed("blocked:app=codex:kind=permission"),
            vec![event("waiting-input")]
        );
        assert_eq!(feed("working:app=codex"), vec![event("prompt-before")]);
        assert_eq!(feed("done:app=codex"), vec![event("turn-end")]);
        assert!(feed("idle:app=codex").is_empty());
        assert_eq!(feed("working:app=codex"), vec![event("prompt-before")]);
        assert_eq!(
            feed("idle:app=codex"),
            vec![OscSignal::AgyIdle { turn_ended: true }]
        );
        // 不带标签的、别家的都不收
        assert!(feed("working").is_empty());
        assert!(feed("working:app=antigravity").is_empty());
    }

    fn run(d: &mut OscStateDetector, input: &[u8]) -> Vec<OscSignal> {
        let mut out = Vec::new();
        d.process(input, |s| out.push(s));
        out
    }

    fn osc(body: &str) -> Vec<u8> {
        let mut v = vec![ESC, OSC_INTRO];
        v.extend_from_slice(body.as_bytes());
        v.extend_from_slice(&[ESC, ST_FINAL]);
        v
    }

    fn started(agent: &str) -> OscSignal {
        OscSignal::Started {
            agent: agent.into(),
        }
    }

    fn event(name: &str) -> OscSignal {
        OscSignal::Event { name: name.into() }
    }

    #[test]
    fn arms_on_agent_command() {
        let mut d = detector();
        assert_eq!(
            run(&mut d, &osc("133;C;claude -p hello")),
            vec![started("claude")]
        );
    }

    #[test]
    fn arms_on_pathed_wrapped_and_windows_commands() {
        let mut d = detector();
        assert_eq!(
            run(&mut d, &osc("133;C;/usr/local/bin/codex exec")),
            vec![started("codex")]
        );
        let mut d2 = detector();
        assert_eq!(
            run(&mut d2, &osc("133;C;npx claude")),
            vec![started("claude")]
        );
        let mut d3 = detector();
        assert_eq!(
            run(&mut d3, &osc(r"133;C;C:\Users\x\AppData\npm\claude.cmd")),
            vec![started("claude")]
        );
    }

    fn osc_bel(body: &str) -> Vec<u8> {
        let mut v = vec![ESC, OSC_INTRO];
        v.extend_from_slice(body.as_bytes());
        v.push(BEL);
        v
    }

    /// agy 1.5.22 交互会话实录的 OSC 7501 序列（BEL 结尾），按原始顺序：
    /// 启动 auth 闪烁 → 信任目录确认 → working → 工具审批 → working → done → idle → 退出时 idle。
    /// msg 的 base64 原文保留（"Sign in required" / "Trust this folder?" /
    /// "Run Curl Shell Command" / "Approve Bash: rm -f /tmp/agy-probe-nonexistent-xyz" / "DONE"）。
    const AGY_RECORDED: &[&str] = &[
        "7501;state=blocked:kind=auth:app=antigravity:msg=U2lnbiBpbiByZXF1aXJlZA==",
        "7501;state=blocked:kind=permission:app=antigravity:msg=VHJ1c3QgdGhpcyBmb2xkZXI/",
        "7501;state=working:app=antigravity:msg=UnVuIEN1cmwgU2hlbGwgQ29tbWFuZA==",
        "7501;state=blocked:kind=permission:app=antigravity:msg=QXBwcm92ZSBCYXNoOiBybSAtZiAvdG1wL2FneS1wcm9iZS1ub25leGlzdGVudC14eXo=",
        "7501;state=working:app=antigravity:msg=UnVuIEN1cmwgU2hlbGwgQ29tbWFuZA==",
        "7501;state=done:app=antigravity:msg=RE9ORQ==",
        "7501;state=idle:app=antigravity",
        "7501;state=idle:app=antigravity",
    ];

    #[test]
    fn agy_osc7501_recorded_session_maps_to_cc_pane_events() {
        let mut d = detector();
        let mut bytes = Vec::new();
        for (i, body) in AGY_RECORDED.iter().enumerate() {
            // 夹上 TUI 重绘噪声（CSI / SGR / 光标）与普通文本
            bytes.extend_from_slice(
                format!("\x1b[{}A\x1b[2K\x1b[38;5;245mline {i}\x1b[0m", i + 1).as_bytes(),
            );
            bytes.extend_from_slice(&osc_bel(body));
        }
        bytes.extend_from_slice(b"\x1b[0 q");

        assert_eq!(
            run(&mut d, &bytes),
            vec![
                event("waiting-input"),
                event("prompt-before"),
                event("waiting-input"),
                event("prompt-before"),
                event("turn-end"),
            ]
        );
        assert!(d.armed, "agy status reports arm the detector");
    }

    #[test]
    fn agy_osc7501_startup_auth_flash_then_idle_is_silent() {
        let mut d = detector();
        let input = [
            osc_bel("7501;state=blocked:kind=auth:app=antigravity:msg=U2lnbiBpbiByZXF1aXJlZA=="),
            osc_bel("7501;state=idle:app=antigravity"),
        ]
        .concat();
        assert!(run(&mut d, &input).is_empty());
    }

    #[test]
    fn agy_osc7501_cancel_idle_ends_turn_and_failed_reports_error() {
        let mut d = detector();
        let input = [
            osc_bel("7501;state=working:app=antigravity"),
            osc_bel("7501;state=working:app=antigravity:msg=eA=="),
            osc_bel("7501;state=idle:app=antigravity"),
            osc_bel("7501;state=working:app=antigravity"),
            osc("7501;state=failed:app=antigravity"),
        ]
        .concat();
        assert_eq!(
            run(&mut d, &input),
            vec![
                event("prompt-before"),
                OscSignal::AgyIdle { turn_ended: true },
                event("prompt-before"),
                event("error"),
            ]
        );
    }

    /// done 的 msg 是 base64 的最终回复，长回复会超过 OSC_MAX：状态仍要报出来。
    #[test]
    fn agy_osc7501_long_done_message_still_ends_the_turn() {
        let mut d = detector();
        run(&mut d, &osc_bel("7501;state=working:app=antigravity"));
        let long_msg = "QUJD".repeat(OSC_MAX);
        let done = osc_bel(&format!("7501;state=done:app=antigravity:msg={long_msg}"));
        assert_eq!(run(&mut d, &done), vec![event("turn-end")]);
        // 后续序列不受影响
        assert_eq!(
            run(&mut d, &osc_bel("7501;state=working:app=antigravity")),
            vec![event("prompt-before")]
        );
    }

    #[test]
    fn agy_osc7501_query_split_chunks_and_unknown_states() {
        let mut d = detector();
        // 能力查询与未知状态
        assert!(run(&mut d, &osc_bel("7501;?")).is_empty());
        assert!(run(&mut d, &osc_bel("7501;state=sleeping:app=antigravity")).is_empty());
        assert!(run(&mut d, &osc_bel("7501;kind=permission")).is_empty());
        // 跨 chunk 分片
        let seq = osc_bel("7501;state=blocked:kind=permission:app=antigravity");
        let (a, b) = seq.split_at(9);
        assert!(run(&mut d, a).is_empty());
        assert_eq!(run(&mut d, b), vec![event("waiting-input")]);
    }

    /// 审阅 #2：别的 CLI 的 PTY 上，7501（带不带 app 标签）一概不进状态机，也不武装。
    #[test]
    fn agy_osc7501_is_ignored_on_other_cli_ptys() {
        let mut d = detector_for("claude");
        let input = [
            osc_bel("7501;state=working:app=antigravity"),
            osc_bel("7501;state=blocked:kind=permission"),
            osc_bel("7501;state=done:app=antigravity"),
        ]
        .concat();
        assert!(run(&mut d, &input).is_empty());
        assert!(!d.armed, "foreign 7501 must not arm the detector");
        // 没武装：之后的 133;D 不会被当成 agent 退出
        assert!(run(&mut d, &osc("133;D;0")).is_empty());
    }

    /// 普通 shell 标签页：只认带 `app=antigravity` 的；不带标签或别的 app 一概忽略。
    #[test]
    fn agy_osc7501_shell_pty_requires_the_app_tag() {
        let mut d = detector();
        let untagged = [
            osc_bel("7501;state=working"),
            osc_bel("7501;state=blocked:kind=permission:app=other"),
            osc_bel("7501;state=idle"),
        ]
        .concat();
        assert!(run(&mut d, &untagged).is_empty());
        assert!(!d.armed);
        assert_eq!(
            run(&mut d, &osc_bel("7501;state=working:app=antigravity")),
            vec![event("prompt-before")]
        );
    }

    /// 不带 app 的变体只在 agy 自己的 PTY 上接受。
    #[test]
    fn agy_osc7501_app_less_variant_only_on_the_agy_pty() {
        let mut d = detector_for("antigravity");
        assert_eq!(
            run(&mut d, &osc_bel("7501;state=working")),
            vec![event("prompt-before")]
        );
        // 明确是别的 app：即使在 agy PTY 上也不认
        assert!(run(&mut d, &osc_bel("7501;state=done:app=other")).is_empty());
        assert_eq!(
            run(&mut d, &osc_bel("7501;state=done")),
            vec![event("turn-end")]
        );
    }

    /// 同一个 shell 里第二次跑 agy：命令结束（133;D）要清掉上一次的去重状态。
    #[test]
    fn agy_osc7501_state_resets_between_runs() {
        let mut d = detector();
        // 第一次：working 后被 Ctrl-C 打断，没有 done / idle
        assert_eq!(
            run(&mut d, &osc_bel("7501;state=working:app=antigravity")),
            vec![event("prompt-before")]
        );
        assert_eq!(
            run(&mut d, &osc("133;D;130")),
            vec![OscSignal::CommandExited {
                exit_code: Some(130)
            }]
        );
        // 第二次：首个 working 不能被当成「同一状态连发」吞掉
        assert_eq!(
            run(&mut d, &osc_bel("7501;state=working:app=antigravity")),
            vec![event("prompt-before")]
        );
    }

    fn run_at(d: &mut OscStateDetector, input: &[u8], now: Instant) -> Vec<OscSignal> {
        let mut out = Vec::new();
        d.process_at(input, now, |s| out.push(s));
        out
    }

    /// 审阅 #5：启动时的信任目录确认 → idle 没进过 working，不算一轮结束（不加 turn、不发
    /// 「完成」）；回到「启动中」。
    #[test]
    fn agy_osc7501_trust_prompt_then_idle_is_not_a_turn_end() {
        let mut d = detector();
        let input = [
            osc_bel("7501;state=blocked:kind=auth:app=antigravity"),
            osc_bel(
                "7501;state=blocked:kind=permission:app=antigravity:msg=VHJ1c3QgdGhpcyBmb2xkZXI/",
            ),
            osc_bel("7501;state=idle:app=antigravity"),
        ]
        .concat();
        assert_eq!(
            run(&mut d, &input),
            vec![
                event("waiting-input"),
                OscSignal::AgyIdle { turn_ended: false }
            ]
        );
        // 真正的一轮：working → 审批 → idle（中途取消）才算结束
        let turn = [
            osc_bel("7501;state=working:app=antigravity"),
            osc_bel("7501;state=blocked:kind=permission:app=antigravity"),
            osc_bel("7501;state=idle:app=antigravity"),
        ]
        .concat();
        assert_eq!(
            run(&mut d, &turn),
            vec![
                event("prompt-before"),
                event("waiting-input"),
                OscSignal::AgyIdle { turn_ended: true }
            ]
        );
    }

    /// auth 只在启动瞬间一闪时忽略：持续超过阈值、或已经工作过之后再出现，就是真的在等登录。
    #[test]
    fn agy_osc7501_persistent_auth_becomes_waiting_input() {
        let t0 = Instant::now();
        let mut d = detector();
        let auth = osc_bel("7501;state=blocked:kind=auth:app=antigravity");
        assert!(run_at(&mut d, &auth, t0).is_empty());
        // 阈值内的后续输出：仍按启动闪烁处理
        assert!(run_at(&mut d, b"redraw", t0 + AGY_AUTH_PERSIST / 2).is_empty());
        // 超过阈值的下一段输出：报等待输入（只报一次）
        assert_eq!(
            run_at(&mut d, b"login url", t0 + AGY_AUTH_PERSIST),
            vec![event("waiting-input")]
        );
        assert!(run_at(&mut d, &auth, t0 + AGY_AUTH_PERSIST * 2).is_empty());

        // 工作过之后的 auth（登录过期）立即算等待输入
        let mut d = detector();
        run_at(&mut d, &osc_bel("7501;state=working:app=antigravity"), t0);
        run_at(&mut d, &osc_bel("7501;state=done:app=antigravity"), t0);
        assert_eq!(run_at(&mut d, &auth, t0), vec![event("waiting-input")]);
    }

    /// 启动闪烁后很快 idle：不报任何东西，挂起的 auth 也清掉（之后不会迟到地报等待输入）。
    #[test]
    fn agy_osc7501_auth_flash_cleared_by_idle_never_reports_late() {
        let t0 = Instant::now();
        let mut d = detector();
        let input = [
            osc_bel("7501;state=blocked:kind=auth:app=antigravity"),
            osc_bel("7501;state=idle:app=antigravity"),
        ]
        .concat();
        assert!(run_at(&mut d, &input, t0).is_empty());
        assert!(run_at(&mut d, b"later output", t0 + AGY_AUTH_PERSIST * 3).is_empty());
    }

    /// 审阅 #6：done 的 msg 跨过 2 KiB 缓冲上限时，BEL / ST 两种结束符、分多个 chunk 到达都要报。
    #[test]
    fn agy_osc7501_long_done_across_the_cap_with_bel_and_st() {
        let header = "7501;state=done:app=antigravity:msg=";
        for body_len in [OSC_MAX - 1, OSC_MAX, OSC_MAX + 1, OSC_MAX * 40] {
            let msg = "A".repeat(body_len.saturating_sub(header.len()));
            let body = format!("{header}{msg}");
            for seq in [osc_bel(&body), osc(&body)] {
                let mut d = detector();
                run(&mut d, &osc_bel("7501;state=working:app=antigravity"));
                // 拆成 4 KiB 的 chunk 喂（PTY 读线程的 buf 大小）
                let mut got = Vec::new();
                for chunk in seq.chunks(4096) {
                    got.extend(run(&mut d, chunk));
                }
                assert_eq!(got, vec![event("turn-end")], "len {body_len}");
                assert_eq!(d.state, State::Ground);
                assert!(d.osc.is_empty() && d.osc_truncated == 0);
            }
        }
    }

    /// 超过 2 KiB + 256 KiB 的 7501 整条丢弃，之后的序列照常解析（不会吞掉后续输出）。
    #[test]
    fn agy_osc7501_overflow_beyond_skip_limit_recovers() {
        let mut d = detector();
        run(&mut d, &osc_bel("7501;state=working:app=antigravity"));
        let msg = "B".repeat(OSC_MAX + OSC7501_SKIP_MAX + 16);
        let runaway = osc_bel(&format!("7501;state=done:app=antigravity:msg={msg}"));
        let mut got = Vec::new();
        for chunk in runaway.chunks(4096) {
            got.extend(run(&mut d, chunk));
        }
        assert!(got.is_empty(), "runaway sequence is dropped: {got:?}");
        assert_eq!(
            run(
                &mut d,
                &osc_bel("7501;state=done:app=antigravity:msg=RE9ORQ==")
            ),
            vec![event("turn-end")]
        );
        // 非 7501 的超长 OSC 不会把截断标记带进下一条
        let long_title = osc(&format!("0;{}", "t".repeat(OSC_MAX * 2)));
        assert!(run(&mut d, &long_title).is_empty());
        assert_eq!(
            run(&mut d, &osc_bel("7501;state=working:app=antigravity")),
            vec![event("prompt-before")]
        );
    }

    #[test]
    fn does_not_arm_on_other_commands() {
        let mut d = detector();
        assert!(run(&mut d, &osc("133;C;vim src/main.rs")).is_empty());
        assert!(run(&mut d, &osc("133;C;cat claude.txt")).is_empty());
        assert!(run(&mut d, &osc("133;C;claudexyz")).is_empty());
    }

    #[test]
    fn ccpanes_marker_silently_arms_and_carries_event() {
        let mut d = detector();
        // 自武装不发 Started（避免 SessionInit 闪烁），只发事件本身
        assert_eq!(
            run(&mut d, &osc("777;notify;CCPanes;claude;prompt-before")),
            vec![event("prompt-before")]
        );
        assert!(d.armed);
        assert_eq!(
            run(&mut d, &osc("777;notify;CCPanes;claude;turn-end")),
            vec![event("turn-end")]
        );
        // 武装后 133;D 能上报退出
        assert_eq!(
            run(&mut d, &osc("133;D;0")),
            vec![OscSignal::CommandExited { exit_code: Some(0) }]
        );
    }

    #[test]
    fn ccpanes_marker_rejects_unknown_agent() {
        let mut d = detector();
        assert!(run(&mut d, &osc("777;notify;CCPanes;evil;turn-end")).is_empty());
        // 同一 chunk 里合法 agent 仍生效
        assert_eq!(
            run(&mut d, &osc("777;notify;CCPanes;codex;waiting-input")),
            vec![event("waiting-input")]
        );
    }

    #[test]
    fn foreign_osc777_and_osc9_are_ignored() {
        // 第三方通知不映射状态：armed 与否都不产生信号（防误报 WaitingInput）
        let mut d = detector();
        assert!(run(&mut d, &osc("777;notify;Other;ready")).is_empty());
        assert!(run(&mut d, &osc("9;needs you")).is_empty());
        run(&mut d, &osc("133;C;codex"));
        assert!(run(&mut d, &osc("777;notify;Other;ready")).is_empty());
        assert!(run(&mut d, &osc("9;needs you")).is_empty());
    }

    fn progress(state: ProgressState, p: u8) -> OscSignal {
        OscSignal::Progress { state, progress: p }
    }

    #[test]
    fn osc94_maps_progress_states() {
        // F5 徽章兜底通道：running/paused/error/indeterminate/none 各子状态
        let mut d = detector();
        assert_eq!(
            run(&mut d, &osc("9;4;1;50")),
            vec![progress(ProgressState::Running, 50)]
        );
        assert_eq!(
            run(&mut d, &osc("9;4;2;0")),
            vec![progress(ProgressState::Paused, 0)]
        );
        assert_eq!(
            run(&mut d, &osc("9;4;3")),
            vec![progress(ProgressState::Error, 0)]
        );
        assert_eq!(
            run(&mut d, &osc("9;4;4;100")),
            vec![progress(ProgressState::Indeterminate, 100)]
        );
        assert_eq!(
            run(&mut d, &osc("9;4;0")),
            vec![progress(ProgressState::None, 0)]
        );
    }

    #[test]
    fn osc94_does_not_arm_or_touch_state_machine() {
        // Progress 是独立通道：不武装（后续 133;D 仍无信号），不发 Started/Event
        let mut d = detector();
        assert_eq!(
            run(&mut d, &osc("9;4;1;50")),
            vec![progress(ProgressState::Running, 50)]
        );
        assert!(!d.armed);
        // 未武装：133;D 不产生 CommandExited（证明没进状态机通道）
        assert!(run(&mut d, &osc("133;D;0")).is_empty());
    }

    #[test]
    fn osc94_clamps_and_rejects_bad_values() {
        let mut d = detector();
        // progress > 100 钳制到 100
        assert_eq!(
            run(&mut d, &osc("9;4;1;255")),
            vec![progress(ProgressState::Running, 100)]
        );
        // 非法 state（>4）忽略
        assert!(run(&mut d, &osc("9;4;5;10")).is_empty());
        // 非进度格式的 OSC 9（纯通知文本）仍忽略——保持防误报约束
        assert!(run(&mut d, &osc("9;some notification text")).is_empty());
        // 非数字 state 忽略
        assert!(run(&mut d, &osc("9;4;abc;10")).is_empty());
    }

    #[test]
    fn osc94_bel_terminated_and_split_chunks() {
        // BEL 终止符同样解析
        let mut d = detector();
        let mut seq = vec![ESC, OSC_INTRO];
        seq.extend_from_slice(b"9;4;1;75");
        seq.push(BEL);
        assert_eq!(
            run(&mut d, &seq),
            vec![progress(ProgressState::Running, 75)]
        );
        // 跨 chunk 分片
        let mut d2 = detector();
        assert!(run(&mut d2, &[ESC, OSC_INTRO]).is_empty());
        assert!(run(&mut d2, b"9;4;2").is_empty());
        let mut out = run(&mut d2, b";30");
        out.extend(run(&mut d2, &[ESC, ST_FINAL]));
        assert_eq!(out, vec![progress(ProgressState::Paused, 30)]);
    }

    #[test]
    fn command_exit_carries_exit_code_and_disarms() {
        let mut d = detector();
        run(&mut d, &osc("133;C;claude"));
        assert_eq!(
            run(&mut d, &osc("133;D;0")),
            vec![OscSignal::CommandExited { exit_code: Some(0) }]
        );
        // 已解除武装：重复 D 无信号
        assert!(run(&mut d, &osc("133;D;0")).is_empty());
        // 未武装时 D 无信号（普通 shell 命令结束）
        let mut d2 = detector();
        assert!(run(&mut d2, &osc("133;D;1")).is_empty());
    }

    #[test]
    fn exit_code_absent_is_none() {
        let mut d = detector();
        run(&mut d, &osc("133;C;claude"));
        assert_eq!(
            run(&mut d, &osc("133;D")),
            vec![OscSignal::CommandExited { exit_code: None }]
        );
    }

    #[test]
    fn ignores_bell_and_plain_output() {
        let mut d = detector();
        run(&mut d, &osc("133;C;claude"));
        assert!(run(&mut d, &[BEL]).is_empty());
        assert!(run(&mut d, b"thinking...\x07more").is_empty());
    }

    #[test]
    fn bel_terminated_osc_title_is_ignored() {
        let mut d = detector();
        run(&mut d, &osc("133;C;claude"));
        let mut seq = vec![ESC, OSC_INTRO];
        seq.extend_from_slice(b"0;set title");
        seq.push(BEL);
        assert!(run(&mut d, &seq).is_empty());
    }

    #[test]
    fn bel_terminates_ccpanes_marker() {
        // BEL 与 ESC\ 一样是合法 OSC 终止符
        let mut d = detector();
        let mut seq = vec![ESC, OSC_INTRO];
        seq.extend_from_slice(b"777;notify;CCPanes;claude;turn-end");
        seq.push(BEL);
        assert_eq!(run(&mut d, &seq), vec![event("turn-end")]);
    }

    #[test]
    fn sequence_split_across_chunks() {
        let mut d = detector();
        assert!(run(&mut d, &[ESC, OSC_INTRO]).is_empty());
        assert!(run(&mut d, b"133;C;cla").is_empty());
        let mut out = run(&mut d, b"ude");
        out.extend(run(&mut d, &[ESC, ST_FINAL]));
        assert_eq!(out, vec![started("claude")]);
    }

    #[test]
    fn oversized_osc_is_dropped_without_panic() {
        let mut d = detector();
        run(&mut d, &osc("133;C;claude"));
        let mut seq = vec![ESC, OSC_INTRO];
        seq.extend(std::iter::repeat_n(b'x', OSC_MAX + 100));
        seq.extend_from_slice(&[ESC, ST_FINAL]);
        assert!(run(&mut d, &seq).is_empty());
        // 后续序列不受影响
        assert_eq!(
            run(&mut d, &osc("777;notify;CCPanes;claude;turn-end")),
            vec![event("turn-end")]
        );
    }

    #[test]
    fn ground_skip_scan_handles_csi_flood() {
        // TUI 典型输出：大量 CSI/SGR 序列夹杂正文，其间的 OSC 标记仍被解析
        let mut d = detector();
        let mut stream = Vec::new();
        for _ in 0..50 {
            stream.extend_from_slice(b"\x1b[2K\x1b[38;5;208mspinner frame\x1b[0m\r");
        }
        stream.extend_from_slice(&osc("777;notify;CCPanes;claude;waiting-input"));
        stream.extend_from_slice(b"\x1b[1mmore output\x1b[0m");
        assert_eq!(run(&mut d, &stream), vec![event("waiting-input")]);
    }

    #[test]
    fn overlong_event_name_is_rejected() {
        let mut d = detector();
        let long = "x".repeat(65);
        assert!(run(&mut d, &osc(&format!("777;notify;CCPanes;claude;{long}"))).is_empty());
    }
}
