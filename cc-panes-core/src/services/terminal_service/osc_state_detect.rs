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
#[path = "osc_state_detect_tests.rs"]
mod tests;
