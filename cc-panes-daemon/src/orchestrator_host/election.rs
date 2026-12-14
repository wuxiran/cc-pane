//! 宿主选举的纯判定（docs/123 §3.3、§3.4、§7；Q4）。
//!
//! 选举只决定「daemon 要不要去申请租约」；**租约才是唯一裁决**：判定为 [`Verdict::Contend`]
//! 之后仍要 `LeaseService::acquire` 成功才算宿主，端口跟着租约走。

/// daemon 不能当宿主的原因（§3.3 的 5 条资格，加上运行期才知道的 DB 状态）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Ineligible {
    /// `CC_PANES_DAEMON_ORCHESTRATOR=0`：硬关，进程生命周期内不变。
    HardOff,
    /// 没有以 `--orchestrator-host` 启动。
    NotRequested,
    /// 跑在 WSL 里：永不当宿主，也不打开 data.db（§3.8）。
    UnderWsl,
    /// 没有显式的 `--orchestrator-port`：daemon 不按自己的 `cfg!` 猜端口（§3.2 第 2 条）。
    NoPort,
    /// 开关是 `desktop`（设置 `orchestrator.host` 或环境变量 `CC_PANES_ORCHESTRATOR_HOST`）。
    SwitchDesktop,
    /// follower 打不开（库不存在、太旧、drvfs、非 WAL ……），带错误码。
    Database(String),
    /// 库比 daemon 的窗口新（新桌面迁过了，旧 daemon 还活着）：让出（§5.4）。
    SchemaNewer { found: i64 },
    /// follower 当前不可写（只读句柄、重查失败等），带原因。
    NotWritable(String),
}

impl Ineligible {
    pub fn code(&self) -> String {
        match self {
            Self::HardOff => "hardOff".into(),
            Self::NotRequested => "notRequested".into(),
            Self::UnderWsl => "underWsl".into(),
            Self::NoPort => "noPort".into(),
            Self::SwitchDesktop => "switchDesktop".into(),
            Self::Database(code) => format!("database:{code}"),
            Self::SchemaNewer { found } => format!("schemaNewer:{found}"),
            Self::NotWritable(reason) => format!("notWritable:{reason}"),
        }
    }
}

/// control WS 上 `kind=desktop` 连接的分类（§3.4、§4.1）。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct DesktopView {
    /// 连上超过 hello 超时还没发 `uiProviderHello`：不认识 route B 的旧桌面，或者开关
    /// 为 `desktop` 的新桌面（两者都要求 daemon 让出）。
    pub legacy: usize,
    /// 刚连上、还在 hello 超时内：未定类。不在宿主时先等它定类再申请。
    pub awaiting_hello: usize,
    /// 已发 hello 的桌面里最高的 `orchestratorProtocol`。
    pub newest_protocol: Option<u32>,
}

/// 一次判定的输入。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ElectionInputs {
    pub eligibility: Result<(), Ineligible>,
    pub desktops: DesktopView,
    /// 本 daemon 的 `orchestratorProtocol`。
    pub own_protocol: u32,
    /// manifest 是 ready、属于别的进程、身份探活通过：别人正在当宿主（不认识租约的旧桌面
    /// 也算）。只在不当宿主时有意义。
    pub foreign_host: bool,
    /// 收到交接请求（`POST /api/orchestrator/handover`），还在保持期内。
    pub handover_requested: bool,
    /// 本 daemon 此刻是不是宿主。
    pub hosting: bool,
}

/// 判定结果。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Verdict {
    /// 去申请（或继续持有）租约。
    Contend,
    /// 不当宿主；正在当就让出。
    Stand(StandReason),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StandReason {
    Ineligible(Ineligible),
    /// 有交接请求。
    HandoverRequested,
    /// 有旧桌面（或开关为 desktop 的桌面）连着：让出，**断开之前不再申请**（§5.5）。
    LegacyDesktop,
    /// 有协议号更高的桌面在线（Q4：协议更新者当宿主）。
    NewerDesktop {
        protocol: u32,
    },
    /// 有桌面刚连上、还没定类。
    AwaitingHello,
    /// 别的进程正占着宿主（manifest + 身份探活）。
    ForeignHost,
}

impl StandReason {
    pub fn code(&self) -> String {
        match self {
            Self::Ineligible(reason) => reason.code(),
            Self::HandoverRequested => "handoverRequested".into(),
            Self::LegacyDesktop => "legacyDesktop".into(),
            Self::NewerDesktop { protocol } => format!("newerDesktop:{protocol}"),
            Self::AwaitingHello => "awaitingHello".into(),
            Self::ForeignHost => "foreignHost".into(),
        }
    }
}

/// 判定。规则按优先级：
/// 1. 没资格 → 不当；
/// 2. 有交接请求 → 让出；
/// 3. 有旧桌面 → 让出（§3.4）；
/// 4. 有协议更高的新桌面 → 让出（Q4；相等时 daemon 当）；
/// 5. 不在宿主时：有未定类的桌面先等，manifest 显示别人是宿主就不抢（§3.4）；
/// 6. 否则申请 / 继续持有。
pub fn decide(inputs: &ElectionInputs) -> Verdict {
    if let Err(reason) = &inputs.eligibility {
        return Verdict::Stand(StandReason::Ineligible(reason.clone()));
    }
    if inputs.handover_requested {
        return Verdict::Stand(StandReason::HandoverRequested);
    }
    if inputs.desktops.legacy > 0 {
        return Verdict::Stand(StandReason::LegacyDesktop);
    }
    if let Some(protocol) = inputs.desktops.newest_protocol {
        if protocol > inputs.own_protocol {
            return Verdict::Stand(StandReason::NewerDesktop { protocol });
        }
    }
    if !inputs.hosting {
        if inputs.desktops.awaiting_hello > 0 {
            return Verdict::Stand(StandReason::AwaitingHello);
        }
        if inputs.foreign_host {
            return Verdict::Stand(StandReason::ForeignHost);
        }
    }
    Verdict::Contend
}

#[cfg(test)]
mod tests {
    use super::*;

    fn inputs() -> ElectionInputs {
        ElectionInputs {
            eligibility: Ok(()),
            desktops: DesktopView::default(),
            own_protocol: 1,
            foreign_host: false,
            handover_requested: false,
            hosting: false,
        }
    }

    #[test]
    fn no_desktop_and_eligible_contends() {
        assert_eq!(decide(&inputs()), Verdict::Contend);
    }

    #[test]
    fn ineligible_never_contends_even_when_hosting() {
        for reason in [
            Ineligible::HardOff,
            Ineligible::SwitchDesktop,
            Ineligible::SchemaNewer { found: 99 },
            Ineligible::Database("DB_FOLLOWER_MISSING".into()),
        ] {
            for hosting in [false, true] {
                let verdict = decide(&ElectionInputs {
                    eligibility: Err(reason.clone()),
                    hosting,
                    ..inputs()
                });
                assert_eq!(
                    verdict,
                    Verdict::Stand(StandReason::Ineligible(reason.clone()))
                );
            }
        }
    }

    #[test]
    fn legacy_desktop_makes_the_daemon_yield_even_when_hosting() {
        for hosting in [false, true] {
            let verdict = decide(&ElectionInputs {
                desktops: DesktopView {
                    legacy: 1,
                    ..Default::default()
                },
                hosting,
                ..inputs()
            });
            assert_eq!(verdict, Verdict::Stand(StandReason::LegacyDesktop));
        }
    }

    #[test]
    fn protocol_tie_goes_to_the_daemon_and_a_newer_desktop_wins() {
        let with_protocol = |protocol, hosting| ElectionInputs {
            desktops: DesktopView {
                newest_protocol: Some(protocol),
                ..Default::default()
            },
            hosting,
            ..inputs()
        };
        assert_eq!(decide(&with_protocol(1, false)), Verdict::Contend);
        assert_eq!(decide(&with_protocol(0, true)), Verdict::Contend);
        assert_eq!(
            decide(&with_protocol(2, true)),
            Verdict::Stand(StandReason::NewerDesktop { protocol: 2 })
        );
    }

    #[test]
    fn unclassified_desktops_and_foreign_hosts_only_block_acquiring() {
        let awaiting = ElectionInputs {
            desktops: DesktopView {
                awaiting_hello: 1,
                ..Default::default()
            },
            ..inputs()
        };
        assert_eq!(
            decide(&awaiting),
            Verdict::Stand(StandReason::AwaitingHello)
        );
        assert_eq!(
            decide(&ElectionInputs {
                hosting: true,
                ..awaiting
            }),
            Verdict::Contend
        );
        let foreign = ElectionInputs {
            foreign_host: true,
            ..inputs()
        };
        assert_eq!(decide(&foreign), Verdict::Stand(StandReason::ForeignHost));
    }

    #[test]
    fn handover_request_yields() {
        let verdict = decide(&ElectionInputs {
            handover_requested: true,
            hosting: true,
            ..inputs()
        });
        assert_eq!(verdict, Verdict::Stand(StandReason::HandoverRequested));
    }
}
